import { describe, expect, it } from "vitest";
import {
  LABEL_PRINT_PRESETS,
  buildLabelPrintPageCss,
  clampCalibrationOffset,
  computeLabelGridPositions,
} from "./label-print-grid";

describe("Label Print Grid & CSS @page Engine (ADR-0019 / R6)", () => {
  it("deve gerar CSS @page exato para rolo 50x30 mm e folha A4 Pimaco A4255", () => {
    const cssRoll = buildLabelPrintPageCss(LABEL_PRINT_PRESETS.roll_50x30);
    expect(cssRoll).toContain("@page { size: 50mm 30mm; margin: 0; }");

    const cssA4 = buildLabelPrintPageCss(LABEL_PRINT_PRESETS.pimaco_a4255);
    expect(cssA4).toContain("@page { size: 210mm 297mm; margin: 0; }");

    const cssCarta = buildLabelPrintPageCss(LABEL_PRINT_PRESETS.pimaco_6180);
    expect(cssCarta).toContain("@page { size: 215.9mm 279.4mm; margin: 0; }");
  });

  it("deve calcular posições milimétricas exatas da grade Pimaco A4255/A4355 (A4 3x9 = 27 etiquetas)", () => {
    const preset = LABEL_PRINT_PRESETS.pimaco_a4255;
    const positions = computeLabelGridPositions(preset, 28);

    expect(positions).toHaveLength(28);
    // Etiqueta 0 (página 0, linha 0, col 0): x = 7.2, y = 9.0
    expect(positions[0]).toEqual({
      index: 0,
      pageIndex: 0,
      row: 0,
      col: 0,
      x_mm: 7.2,
      y_mm: 9.0,
      width_mm: 63.5,
      height_mm: 31.0,
    });
    // Etiqueta 2 (página 0, linha 0, col 2): x = 7.2 + 2*66.05 = 139.3; borda direita = 139.3 + 63.5 = 202.8 <= 210 mm
    expect(positions[2].x_mm).toBe(139.3);
    expect(positions[2].y_mm).toBe(9.0);
    expect(positions[2].x_mm + positions[2].width_mm).toBeCloseTo(202.8, 2);

    // Etiqueta 26 (última da página 0: linha 8, col 2): y = 9.0 + 8*31.0 = 257.0; borda inferior = 288.0 <= 297 mm
    expect(positions[26].pageIndex).toBe(0);
    expect(positions[26].row).toBe(8);
    expect(positions[26].col).toBe(2);
    expect(positions[26].y_mm).toBe(257.0);
    expect(positions[26].y_mm + positions[26].height_mm).toBeCloseTo(288.0, 2);

    // Etiqueta 27 (primeira da página 1)
    expect(positions[27].pageIndex).toBe(1);
    expect(positions[27].row).toBe(0);
    expect(positions[27].col).toBe(0);
    expect(positions[27].x_mm).toBe(7.2);
    expect(positions[27].y_mm).toBe(9.0);
  });

  it("deve validar enquadramento físico de todos os presets pré-cortados dentro dos limites da folha", () => {
    const sheetKeys = [
      "pimaco_a4255",
      "pimaco_a4251",
      "pimaco_6180",
      "pimaco_6182",
    ] as const;

    for (const key of sheetKeys) {
      const preset = LABEL_PRINT_PRESETS[key];
      const perPage = preset.columns * preset.rows;
      const positions = computeLabelGridPositions(preset, perPage);
      expect(positions).toHaveLength(perPage);

      for (const pos of positions) {
        expect(pos.pageIndex).toBe(0);
        expect(pos.x_mm).toBeGreaterThanOrEqual(0);
        expect(pos.y_mm).toBeGreaterThanOrEqual(0);
        expect(pos.x_mm + pos.width_mm).toBeLessThanOrEqual(
          preset.page_width_mm + 0.01,
        );
        expect(pos.y_mm + pos.height_mm).toBeLessThanOrEqual(
          preset.page_height_mm + 0.01,
        );
      }
    }
  });

  it("deve aplicar deslocamento de calibração X e Y em mm em todas as etiquetas e no CSS", () => {
    const preset = LABEL_PRINT_PRESETS.pimaco_6180;
    const base = computeLabelGridPositions(preset, 4, {
      offsetXmm: 0,
      offsetYmm: 0,
    });
    const shifted = computeLabelGridPositions(preset, 4, {
      offsetXmm: 1.5,
      offsetYmm: -2.0,
    });

    for (let i = 0; i < 4; i++) {
      expect(shifted[i].x_mm).toBeCloseTo(base[i].x_mm + 1.5, 3);
      expect(shifted[i].y_mm).toBeCloseTo(base[i].y_mm - 2.0, 3);
    }

    const css = buildLabelPrintPageCss(preset, {
      offsetXmm: 1.5,
      offsetYmm: -2.0,
    });
    expect(css).toContain("transform: translate(1.5mm, -2mm);");

    // Clamping de segurança em [-20, 20] mm
    expect(clampCalibrationOffset({ offsetXmm: 99, offsetYmm: -50 })).toEqual({
      offsetXmm: 20,
      offsetYmm: -20,
    });
  });
});
