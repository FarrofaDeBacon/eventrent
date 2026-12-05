/**
 * Motor Determinístico de Grade de Impressão e CSS @page para Etiquetas (ADR-0019 / ADR-0020 / R6)
 *
 * Fontes técnicas dos presets pré-cortados (citadas no ADR-0019):
 * - Pimaco A4255 / A4355 (BIC/Pimaco Brasil, folha A4 210x297 mm): 3x9 = 27 etq, 63,5x31,0 mm, top 9,0, left 7,2, pitchX 66,05, pitchY 31,0
 * - Pimaco A4251 / A4351 (BIC/Pimaco Brasil, folha A4 210x297 mm): 5x13 = 65 etq, 38,2x21,2 mm, top 10,7, left 4,7, pitchX 40,6, pitchY 21,2
 * - Pimaco 6180 / Avery 5160 (BIC/Pimaco Brasil, folha Carta 215,9x279,4 mm): 3x10 = 30 etq, 66,7x25,4 mm, top 12,7, left 4,8, pitchX 69,85, pitchY 25,4
 * - Pimaco 6182 / Avery 5162 (BIC/Pimaco Brasil, folha Carta 215,9x279,4 mm): 2x7 = 14 etq, 101,6x33,9 mm, top 21,2, left 4,0, pitchX 106,4, pitchY 33,9
 */

export type LabelPresetKey =
  | "roll_50x30"
  | "roll_60x40"
  | "roll_100x50"
  | "pimaco_a4255"
  | "pimaco_a4251"
  | "pimaco_6180"
  | "pimaco_6182";

export interface LabelPrintPreset {
  key: LabelPresetKey;
  name: string;
  description: string;
  manufacturerSource: string;
  media_type: "roll" | "sheet_a4";
  page_width_mm: number;
  page_height_mm: number;
  width_mm: number;
  height_mm: number;
  columns: number;
  rows: number;
  top_margin_mm: number;
  left_margin_mm: number;
  horizontal_pitch_mm: number;
  vertical_pitch_mm: number;
}

export interface PrintCalibrationOffset {
  offsetXmm: number;
  offsetYmm: number;
}

export interface ComputedLabelPosition {
  index: number;
  pageIndex: number;
  row: number;
  col: number;
  x_mm: number;
  y_mm: number;
  width_mm: number;
  height_mm: number;
}

export const LABEL_PRINT_PRESETS: Record<LabelPresetKey, LabelPrintPreset> = {
  roll_50x30: {
    key: "roll_50x30",
    name: "Rolo 50x30 mm",
    description:
      "Bobina térmica contínua (Zebra, Argox, Elgin) para cabos e microfones",
    manufacturerSource: "Padrão industrial de bobina térmica 50x30 mm",
    media_type: "roll",
    page_width_mm: 50,
    page_height_mm: 30,
    width_mm: 50,
    height_mm: 30,
    columns: 1,
    rows: 1,
    top_margin_mm: 0,
    left_margin_mm: 0,
    horizontal_pitch_mm: 50,
    vertical_pitch_mm: 30,
  },
  roll_60x40: {
    key: "roll_60x40",
    name: "Rolo 60x40 mm",
    description:
      "Bobina térmica intermediária para periféricos, DIs e acessórios",
    manufacturerSource: "Padrão industrial de bobina térmica 60x40 mm",
    media_type: "roll",
    page_width_mm: 60,
    page_height_mm: 40,
    width_mm: 60,
    height_mm: 40,
    columns: 1,
    rows: 1,
    top_margin_mm: 0,
    left_margin_mm: 0,
    horizontal_pitch_mm: 60,
    vertical_pitch_mm: 40,
  },
  roll_100x50: {
    key: "roll_100x50",
    name: "Rolo 100x50 mm",
    description:
      "Bobina térmica contínua para moving lights, cases e caixas acústicas",
    manufacturerSource: "Padrão industrial de bobina térmica 100x50 mm",
    media_type: "roll",
    page_width_mm: 100,
    page_height_mm: 50,
    width_mm: 100,
    height_mm: 50,
    columns: 1,
    rows: 1,
    top_margin_mm: 0,
    left_margin_mm: 0,
    horizontal_pitch_mm: 100,
    vertical_pitch_mm: 50,
  },
  pimaco_a4255: {
    key: "pimaco_a4255",
    name: "Pimaco A4255 / A4355 (A4)",
    description:
      "Folha A4 (210x297 mm): 27 etiquetas (3 col x 9 lin, 63,5 x 31,0 mm)",
    manufacturerSource:
      "Catálogo Técnico Pimaco/BIC Brasil — Referências A4255 / A4355",
    media_type: "sheet_a4",
    page_width_mm: 210,
    page_height_mm: 297,
    width_mm: 63.5,
    height_mm: 31.0,
    columns: 3,
    rows: 9,
    top_margin_mm: 9.0,
    left_margin_mm: 7.2,
    horizontal_pitch_mm: 66.05,
    vertical_pitch_mm: 31.0,
  },
  pimaco_a4251: {
    key: "pimaco_a4251",
    name: "Pimaco A4251 / A4351 (A4)",
    description:
      "Folha A4 (210x297 mm): 65 etiquetas (5 col x 13 lin, 38,2 x 21,2 mm)",
    manufacturerSource:
      "Catálogo Técnico Pimaco/BIC Brasil — Referências A4251 / A4351",
    media_type: "sheet_a4",
    page_width_mm: 210,
    page_height_mm: 297,
    width_mm: 38.2,
    height_mm: 21.2,
    columns: 5,
    rows: 13,
    top_margin_mm: 10.7,
    left_margin_mm: 4.7,
    horizontal_pitch_mm: 40.6,
    vertical_pitch_mm: 21.2,
  },
  pimaco_6180: {
    key: "pimaco_6180",
    name: "Pimaco 6180 / Avery 5160 (Carta)",
    description:
      "Folha Carta (215,9x279,4 mm): 30 etiquetas (3 col x 10 lin, 66,7 x 25,4 mm)",
    manufacturerSource:
      "Catálogo Técnico Pimaco/BIC Brasil (6180) / Especificação Avery 5160",
    media_type: "sheet_a4",
    page_width_mm: 215.9,
    page_height_mm: 279.4,
    width_mm: 66.7,
    height_mm: 25.4,
    columns: 3,
    rows: 10,
    top_margin_mm: 12.7,
    left_margin_mm: 4.8,
    horizontal_pitch_mm: 69.85,
    vertical_pitch_mm: 25.4,
  },
  pimaco_6182: {
    key: "pimaco_6182",
    name: "Pimaco 6182 / Avery 5162 (Carta)",
    description:
      "Folha Carta (215,9x279,4 mm): 14 etiquetas (2 col x 7 lin, 101,6 x 33,9 mm)",
    manufacturerSource:
      "Catálogo Técnico Pimaco/BIC Brasil (6182) / Especificação Avery 5162",
    media_type: "sheet_a4",
    page_width_mm: 215.9,
    page_height_mm: 279.4,
    width_mm: 101.6,
    height_mm: 33.9,
    columns: 2,
    rows: 7,
    top_margin_mm: 21.2,
    left_margin_mm: 4.0,
    horizontal_pitch_mm: 106.4,
    vertical_pitch_mm: 33.9,
  },
};

export function clampCalibrationOffset(
  calibration: PrintCalibrationOffset,
): PrintCalibrationOffset {
  const safeX = Number.isFinite(calibration.offsetXmm)
    ? Math.max(-20, Math.min(20, calibration.offsetXmm))
    : 0;
  const safeY = Number.isFinite(calibration.offsetYmm)
    ? Math.max(-20, Math.min(20, calibration.offsetYmm))
    : 0;
  return {
    offsetXmm: Math.round(safeX * 100) / 100,
    offsetYmm: Math.round(safeY * 100) / 100,
  };
}

function roundMm(value: number): number {
  return Math.round(value * 1000) / 1000;
}

/**
 * Calcula a posição absoluta (x_mm, y_mm) de cada etiqueta na folha/rolo,
 * já aplicando os deslocamentos de calibração X e Y em milímetros.
 */
export function computeLabelGridPositions(
  preset: LabelPrintPreset,
  count: number,
  calibration: PrintCalibrationOffset = { offsetXmm: 0, offsetYmm: 0 },
): ComputedLabelPosition[] {
  if (count <= 0) return [];
  const cal = clampCalibrationOffset(calibration);
  const perPage = Math.max(1, preset.columns * preset.rows);
  const positions: ComputedLabelPosition[] = [];

  for (let i = 0; i < count; i++) {
    const pageIndex = Math.floor(i / perPage);
    const indexInPage = i % perPage;
    const row = Math.floor(indexInPage / preset.columns);
    const col = indexInPage % preset.columns;

    const x_mm = roundMm(
      preset.left_margin_mm + col * preset.horizontal_pitch_mm + cal.offsetXmm,
    );
    const y_mm = roundMm(
      preset.top_margin_mm + row * preset.vertical_pitch_mm + cal.offsetYmm,
    );

    positions.push({
      index: i,
      pageIndex,
      row,
      col,
      x_mm,
      y_mm,
      width_mm: preset.width_mm,
      height_mm: preset.height_mm,
    });
  }

  return positions;
}

/**
 * Gera a regra CSS @page exata em milímetros para o preset selecionado,
 * sem interpolação de texto livre do usuário (apenas números finitos sanitizados).
 */
export function buildLabelPrintPageCss(
  preset: LabelPrintPreset,
  calibration: PrintCalibrationOffset = { offsetXmm: 0, offsetYmm: 0 },
): string {
  const cal = clampCalibrationOffset(calibration);
  const pw = roundMm(preset.page_width_mm);
  const ph = roundMm(preset.page_height_mm);
  return [
    `@page { size: ${pw}mm ${ph}mm; margin: 0; }`,
    `@media print {`,
    `  .print-sheet-page { width: ${pw}mm; height: ${ph}mm; position: relative; page-break-after: always; break-after: page; overflow: hidden; }`,
    `  .print-sheet-page:last-child { page-break-after: auto; break-after: auto; }`,
    `  .print-calibration-layer { transform: translate(${cal.offsetXmm}mm, ${cal.offsetYmm}mm); }`,
    `}`,
  ].join("\n");
}
