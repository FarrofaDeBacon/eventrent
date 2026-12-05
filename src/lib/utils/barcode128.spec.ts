import { describe, expect, it } from "vitest";
import {
  CODE128_PATTERNS,
  CODE_A_SWITCH,
  CODE_B_SWITCH,
  CODE_C_SWITCH,
  MIN_MODULE_WIDTH,
  MIN_QUIET_ZONE_MODULES,
  START_CODE_A,
  START_CODE_B,
  START_CODE_C,
  STOP_CODE,
  computeCode128BChecksum,
  encodeCode128Auto,
  encodeCode128B,
  generateCode128Svg,
} from "./barcode128";

describe("Code 128 Barcode Engine — Subconjuntos A, B e C (ADR-0020 / R5)", () => {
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

  it("deve bater com os vetores conhecidos calculados à mão (módulo 103) para PLI-0001, EQ000001 e CASE-0001", () => {
    // 1) "PLI-0001"
    // Code 128B: 104 + 1*48(P) + 2*44(L) + 3*41(I) + 4*13(-) + 5*16(0) + 6*16(0) + 7*16(0) + 8*17(1) = 839; 839 % 103 = 15
    expect(computeCode128BChecksum("PLI-0001")).toBe(15);
    expect(encodeCode128B("PLI-0001").checksum).toBe(15);
    // Code 128 Auto (B -> C): 104 + 1*48 + 2*44 + 3*41 + 4*13 + 5*99(CODE_C) + 6*0(00) + 7*1(01) = 917; 917 % 103 = 93
    const autoPli = encodeCode128Auto("PLI-0001");
    expect(autoPli.indices).toEqual([
      START_CODE_B,
      48,
      44,
      41,
      13,
      CODE_C_SWITCH,
      0,
      1,
      93,
      STOP_CODE,
    ]);
    expect(autoPli.checksum).toBe(93);

    // 2) "EQ000001"
    // Code 128B: 104 + 1*37(E) + 2*49(Q) + 3*16 + 4*16 + 5*16 + 6*16 + 7*16 + 8*17 = 775; 775 % 103 = 54
    expect(computeCode128BChecksum("EQ000001")).toBe(54);
    expect(encodeCode128B("EQ000001").checksum).toBe(54);
    // Code 128 Auto (B -> C): 104 + 1*37 + 2*49 + 3*99(CODE_C) + 4*0(00) + 5*0(00) + 6*1(01) = 542; 542 % 103 = 27
    const autoEq = encodeCode128Auto("EQ000001");
    expect(autoEq.indices).toEqual([
      START_CODE_B,
      37,
      49,
      CODE_C_SWITCH,
      0,
      0,
      1,
      27,
      STOP_CODE,
    ]);
    expect(autoEq.checksum).toBe(27);

    // 3) "CASE-0001"
    // Code 128B: 104 + 1*35(C) + 2*33(A) + 3*51(S) + 4*37(E) + 5*13(-) + 6*16 + 7*16 + 8*16 + 9*17 = 1060; 1060 % 103 = 30
    expect(computeCode128BChecksum("CASE-0001")).toBe(30);
    expect(encodeCode128B("CASE-0001").checksum).toBe(30);
    // Code 128 Auto (B -> C): 104 + 1*35 + 2*33 + 3*51 + 4*37 + 5*13 + 6*99(CODE_C) + 7*0(00) + 8*1(01) = 1173; 1173 % 103 = 40
    const autoCase = encodeCode128Auto("CASE-0001");
    expect(autoCase.indices).toEqual([
      START_CODE_B,
      35,
      33,
      51,
      37,
      13,
      CODE_C_SWITCH,
      0,
      1,
      40,
      STOP_CODE,
    ]);
    expect(autoCase.checksum).toBe(40);
  });

  it("deve realizar troca automática entre os subconjuntos A, B e C", () => {
    // Somente dígitos pares inicia direto em Start C
    const pureDigits = encodeCode128Auto("123456");
    expect(pureDigits.indices[0]).toBe(START_CODE_C);
    expect(pureDigits.subsetsUsed).toEqual(["C"]);

    // Caractere de controle (\t = ASCII 9) seguido de minúsculas e depois 4 dígitos: A -> B -> C
    const mixedABC = encodeCode128Auto("AB\tabc1234");
    expect(mixedABC.indices[0]).toBe(START_CODE_A);
    expect(mixedABC.indices).toContain(CODE_B_SWITCH);
    expect(mixedABC.indices).toContain(CODE_C_SWITCH);
    expect(mixedABC.subsetsUsed).toContain("A");
    expect(mixedABC.subsetsUsed).toContain("B");
    expect(mixedABC.subsetsUsed).toContain("C");

    // Minúsculas -> controle (\r = ASCII 13) -> dígitos -> minúsculas: B -> A -> C -> B
    const mixedBACB = encodeCode128Auto("eq\r0001z");
    expect(mixedBACB.indices[0]).toBe(START_CODE_B);
    expect(mixedBACB.indices).toContain(CODE_A_SWITCH);
    expect(mixedBACB.indices).toContain(CODE_C_SWITCH);
    expect(mixedBACB.indices).toContain(CODE_B_SWITCH);
  });

  it("deve rejeitar texto vazio e caracteres fora do conjunto permitido", () => {
    expect(() => computeCode128BChecksum("")).toThrow(
      "Texto para código de barras não pode ser vazio",
    );
    expect(() => encodeCode128Auto("")).toThrow(
      "Texto para código de barras não pode ser vazio",
    );
    expect(() => encodeCode128Auto("Áudio")).toThrow("Caractere inválido 'Á'");
    expect(() => encodeCode128Auto("TAG-€01")).toThrow("Caractere inválido");
    expect(() => encodeCode128Auto("DEL\x7fCHAR")).toThrow(
      "Caractere inválido",
    );
    expect(() => computeCode128BChecksum("Linha\nNova")).toThrow(
      "Caractere inválido",
    );
  });

  it("deve impor zona silenciosa mínima de 10 módulos e largura mínima de módulo >= 1", () => {
    expect(MIN_QUIET_ZONE_MODULES).toBe(10);
    expect(MIN_MODULE_WIDTH).toBe(1);

    const encoded = encodeCode128Auto("EQ000001");
    // 9 símbolos (StartB, E, Q, CodeC, 00, 00, 01, Checksum, Stop) = 8*11 + 13 = 101 módulos
    expect(encoded.totalModules).toBe(8 * 11 + 13);

    const svgLowParams = generateCode128Svg("EQ000001", {
      quietZone: 2,
      moduleWidth: 0.25,
    });
    const svgMinParams = generateCode128Svg("EQ000001", {
      quietZone: 10,
      moduleWidth: 1,
    });

    // Ambos devem ter largura total = (101 + 10 + 10) * 1 = 121
    expect(svgLowParams).toBe(svgMinParams);
    expect(svgLowParams).toContain('width="121"');
    expect(svgLowParams).toContain('viewBox="0 0 121 50"');
    // Primeira barra começa exatamente no módulo 10 (quiet zone esquerda = 10)
    expect(svgLowParams).toContain('<rect x="10" y="0"');
  });

  it("deve gerar SVG vetorial puro válido com alto contraste e texto legível opcional", () => {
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
  });
});
