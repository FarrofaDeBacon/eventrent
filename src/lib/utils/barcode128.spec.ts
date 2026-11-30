import { describe, expect, it } from "vitest";
import {
  CODE128_PATTERNS,
  START_CODE_B,
  STOP_CODE,
  computeCode128BChecksum,
  encodeCode128B,
  generateCode128Svg,
} from "./barcode128";

describe("Code 128B Barcode Engine (ADR-0020)", () => {
  it("deve possuir 107 padrões canônicos com larguras de módulos rigorosamente válidas", () => {
    expect(CODE128_PATTERNS).toHaveLength(107);

    // Índices de 0 a 105: exatamente 6 elementos somando 11 módulos
    for (let i = 0; i < 106; i++) {
      const pattern = CODE128_PATTERNS[i];
      expect(pattern).toHaveLength(6);
      const sum = pattern
        .split("")
        .reduce((acc, digit) => acc + parseInt(digit, 10), 0);
      expect(sum).toBe(11);
    }

    // Índice 106 (Stop): exatamente 7 elementos somando 13 módulos
    const stopPattern = CODE128_PATTERNS[STOP_CODE];
    expect(stopPattern).toBe("2331112");
    expect(stopPattern).toHaveLength(7);
    const stopSum = stopPattern
      .split("")
      .reduce((acc, digit) => acc + parseInt(digit, 10), 0);
    expect(stopSum).toBe(13);
  });

  it("deve calcular checksum Módulo 103 exato para vetores de teste conhecidos", () => {
    // Vetor '1':
    // Start B (104) + 1 * (49 - 32 = 17) = 121
    // 121 % 103 = 18
    expect(computeCode128BChecksum("1")).toBe(18);

    // Vetor 'EQ000001':
    // Start B (104) + 1*37 + 2*49 + 3*16 + 4*16 + 5*16 + 6*16 + 7*16 + 8*17 = 775
    // 775 % 103 = 54
    expect(computeCode128BChecksum("EQ000001")).toBe(54);

    // Vetor 'ILU-2026-0001':
    expect(computeCode128BChecksum("ILU-2026-0001")).toBeGreaterThanOrEqual(0);
    expect(computeCode128BChecksum("ILU-2026-0001")).toBeLessThan(103);
  });

  it("deve rejeitar texto vazio ou caracteres fora da faixa ASCII 32..126", () => {
    expect(() => computeCode128BChecksum("")).toThrow(
      "Texto para código de barras não pode ser vazio",
    );
    expect(() => computeCode128BChecksum("Áudio")).toThrow(
      "Caractere inválido 'Á'",
    );
    expect(() => computeCode128BChecksum("Linha\nNova")).toThrow(
      "Caractere inválido",
    );
  });

  it("deve codificar símbolos iniciando com Start B e terminando com Checksum e Stop", () => {
    const encoded = encodeCode128B("EQ000001");
    expect(encoded.indices[0]).toBe(START_CODE_B);
    expect(encoded.indices[encoded.indices.length - 2]).toBe(54); // Checksum
    expect(encoded.indices[encoded.indices.length - 1]).toBe(STOP_CODE);
    expect(encoded.indices).toHaveLength(1 + 8 + 1 + 1); // Start + 8 chars + Checksum + Stop = 11

    // Módulos totais: 10 símbolos de 11 módulos + 1 Stop de 13 módulos = 123 módulos
    expect(encoded.totalModules).toBe(10 * 11 + 13);
  });

  it("deve gerar SVG vetorial puro válido com zonas de silêncio e alto contraste", () => {
    const svg = generateCode128Svg("EQ000001", {
      height: 40,
      moduleWidth: 2,
      quietZone: 10,
      showText: true,
    });

    expect(svg).toContain("<svg");
    expect(svg).toContain("</svg>");
    expect(svg).toContain("viewBox=");
    expect(svg).toContain('fill="#ffffff"');
    expect(svg).toContain('fill="#000000"');
    expect(svg).toContain("<text");
    expect(svg).toContain("EQ000001");
    expect(svg).toContain(
      "font-family=\"Consolas, 'Liberation Mono', Monaco, Courier, monospace\"",
    );
  });

  it("deve forçar quiet zone mínima de 10 módulos mesmo se configurado menor", () => {
    const svgLowQuiet = generateCode128Svg("TEST", {
      quietZone: 2,
      moduleWidth: 1,
    });
    const svgDefaultQuiet = generateCode128Svg("TEST", {
      quietZone: 10,
      moduleWidth: 1,
    });

    // Ambos devem ter as mesmas dimensões pois quietZone mínima é 10
    expect(svgLowQuiet).toBe(svgDefaultQuiet);
  });
});
