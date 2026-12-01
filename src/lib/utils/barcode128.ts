/**
 * Motor de Geração de Código 128 (Subconjuntos A, B e C com troca automática) em TypeScript Puro (ADR-0020)
 *
 * Características:
 * - 100% vetorial (SVG) sem dependências externas.
 * - Subconjunto A: ASCII 0 a 95 (controle, maiúsculas, dígitos e pontuação).
 * - Subconjunto B: ASCII 32 a 126 (caracteres imprimíveis).
 * - Subconjunto C: pares numéricos compactos 00 a 99 (alta densidade).
 * - Cálculo determinístico de checksum Módulo 103 (ISO/IEC 15417).
 * - Zona de silêncio (Quiet Zone) mínima obrigatória de 10 módulos à esquerda e à direita.
 * - Largura mínima de módulo (>= 1 unidade SVG) para leitura confiável em scanners laser e CCD.
 */

export type Code128Mode = "auto" | "B";

export interface Code128SvgOptions {
  height?: number; // Altura em unidades SVG (padrão: 50)
  moduleWidth?: number; // Largura do módulo em unidades SVG (padrão: 2, mínimo: 1)
  quietZone?: number; // Módulos de margem lateral (padrão: 10, mínimo: 10)
  showText?: boolean; // Se renderiza o texto humano legível abaixo das barras
  textFontSize?: number; // Tamanho da fonte do texto legível (padrão: 14)
  mode?: Code128Mode; // "auto" (troca automática A/B/C) ou "B" (Code 128B puro)
}

export const MIN_QUIET_ZONE_MODULES = 10;
export const MIN_MODULE_WIDTH = 1;

// Tabela canônica de padrões Code 128 (índices 0 a 106).
// Dígitos ímpares (0, 2, 4) são barras; pares (1, 3, 5) são espaços.
// O índice 106 (Stop) possui 7 elementos (barra final de terminação).
export const CODE128_PATTERNS: readonly string[] = [
  "212222",
  "222122",
  "222221",
  "121223",
  "121322",
  "131222",
  "122213",
  "122312",
  "132212",
  "221213",
  "221312",
  "231212",
  "112232",
  "122132",
  "122231",
  "113222",
  "123122",
  "123221",
  "223211",
  "221132",
  "221231",
  "213212",
  "223112",
  "312131",
  "311222",
  "321122",
  "321221",
  "312212",
  "322112",
  "322211",
  "212123",
  "212321",
  "232121",
  "111323",
  "131123",
  "131321",
  "112313",
  "132113",
  "132311",
  "211313",
  "231113",
  "231311",
  "112133",
  "112331",
  "132131",
  "113123",
  "113321",
  "133121",
  "313121",
  "211331",
  "231131",
  "213113",
  "213311",
  "213131",
  "311123",
  "311321",
  "331121",
  "312113",
  "312311",
  "332111",
  "314111",
  "221411",
  "431111",
  "111224",
  "111422",
  "121124",
  "121421",
  "141122",
  "141221",
  "112214",
  "112412",
  "122114",
  "122411",
  "142112",
  "142211",
  "241211",
  "221114",
  "413111",
  "241112",
  "134111",
  "111242",
  "121142",
  "121241",
  "114212",
  "124112",
  "124211",
  "411212",
  "421112",
  "421211",
  "212141",
  "214121",
  "412121",
  "111143",
  "111341",
  "131141",
  "114113",
  "114311",
  "411113",
  "411311",
  "113141",
  "114131",
  "311141",
  "411131",
  "211412",
  "211214",
  "211232",
  "2331112",
];

export const CODE_C_SWITCH = 99;
export const CODE_B_SWITCH = 100;
export const CODE_A_SWITCH = 101;
export const START_CODE_A = 103;
export const START_CODE_B = 104;
export const START_CODE_C = 105;
export const STOP_CODE = 106;

/**
 * Calcula o checksum Módulo 103 a partir de uma lista de índices [Start, d1, d2, ..., dn].
 */
export function computeCode128ChecksumFromIndices(
  dataWithStart: readonly number[],
): number {
  if (dataWithStart.length < 2) {
    throw new Error("Sequência Code 128 deve conter Start e ao menos 1 dado.");
  }
  let sum = dataWithStart[0];
  for (let i = 1; i < dataWithStart.length; i++) {
    sum += i * dataWithStart[i];
  }
  return sum % 103;
}

/**
 * Calcula o caractere de verificação (checksum) Módulo 103 para Code 128B puro.
 */
export function computeCode128BChecksum(text: string): number {
  if (text.length === 0) {
    throw new Error("Texto para código de barras não pode ser vazio.");
  }

  const indices: number[] = [START_CODE_B];
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 32 || code > 126) {
      throw new Error(
        `Caractere inválido '${text[i]}' (ASCII ${code}) para Code 128B. Permitidos apenas ASCII 32 a 126.`,
      );
    }
    indices.push(code - 32);
  }

  return computeCode128ChecksumFromIndices(indices);
}

/**
 * Codifica o texto em uma sequência completa de índices de símbolos Code 128B puro.
 */
export function encodeCode128B(text: string): {
  indices: number[];
  checksum: number;
  totalModules: number;
} {
  const checksum = computeCode128BChecksum(text);
  const indices: number[] = [START_CODE_B];

  for (let i = 0; i < text.length; i++) {
    indices.push(text.charCodeAt(i) - 32);
  }

  indices.push(checksum);
  indices.push(STOP_CODE);

  // Calcula total de módulos: cada símbolo exceto stop tem 11 módulos; stop tem 13 módulos
  const totalModules = (indices.length - 1) * 11 + 13;

  return { indices, checksum, totalModules };
}

function countConsecutiveDigits(text: string, start: number): number {
  let count = 0;
  while (start + count < text.length) {
    const c = text.charCodeAt(start + count);
    if (c >= 48 && c <= 57) {
      count++;
    } else {
      break;
    }
  }
  return count;
}

function encodeCharInSubsetA(code: number): number {
  if (code >= 32 && code <= 95) return code - 32;
  if (code >= 0 && code <= 31) return code + 64;
  throw new Error(`Caractere ASCII ${code} fora do subconjunto Code 128A.`);
}

function encodeCharInSubsetB(code: number): number {
  if (code >= 32 && code <= 126) return code - 32;
  throw new Error(`Caractere ASCII ${code} fora do subconjunto Code 128B.`);
}

function nextSubsetForNonDigit(text: string, start: number): "A" | "B" {
  for (let k = start; k < text.length; k++) {
    const code = text.charCodeAt(k);
    if (code >= 0 && code <= 31) return "A";
    if (code >= 96 && code <= 126) return "B";
  }
  return "B";
}

/**
 * Codifica o texto em Code 128 com seleção e troca automática entre os subconjuntos A, B e C
 * seguindo a norma ISO/IEC 15417. Rejeita caracteres fora do conjunto ASCII 0..126.
 */
export function encodeCode128Auto(text: string): {
  indices: number[];
  checksum: number;
  totalModules: number;
  subsetsUsed: Array<"A" | "B" | "C">;
} {
  if (text.length === 0) {
    throw new Error("Texto para código de barras não pode ser vazio.");
  }

  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 0 || code > 126) {
      throw new Error(
        `Caractere inválido '${text[i]}' (código ${code}) para Code 128. Permitidos apenas caracteres ASCII 0 a 126.`,
      );
    }
  }

  const indices: number[] = [];
  const subsetsUsedSet = new Set<"A" | "B" | "C">();
  let currentSubset: "A" | "B" | "C";

  const leadingDigits = countConsecutiveDigits(text, 0);
  if (
    leadingDigits >= 4 ||
    (leadingDigits >= 2 &&
      leadingDigits === text.length &&
      leadingDigits % 2 === 0)
  ) {
    currentSubset = "C";
    indices.push(START_CODE_C);
  } else {
    currentSubset = nextSubsetForNonDigit(text, 0);
    indices.push(currentSubset === "A" ? START_CODE_A : START_CODE_B);
  }
  subsetsUsedSet.add(currentSubset);

  let i = 0;
  while (i < text.length) {
    const digits = countConsecutiveDigits(text, i);

    if (currentSubset === "C") {
      if (digits >= 2) {
        const pair = parseInt(text.slice(i, i + 2), 10);
        indices.push(pair);
        i += 2;
        continue;
      }
      const nextSub = nextSubsetForNonDigit(text, i);
      indices.push(nextSub === "A" ? CODE_A_SWITCH : CODE_B_SWITCH);
      currentSubset = nextSub;
      subsetsUsedSet.add(currentSubset);
      continue;
    }

    // Troca para Code C se houver >= 4 dígitos consecutivos (ou resto par >= 4 após emitir 1 dígito se ímpar)
    if (digits >= 4) {
      if (digits % 2 === 1) {
        const code = text.charCodeAt(i);
        indices.push(
          currentSubset === "A"
            ? encodeCharInSubsetA(code)
            : encodeCharInSubsetB(code),
        );
        i++;
      }
      indices.push(CODE_C_SWITCH);
      currentSubset = "C";
      subsetsUsedSet.add("C");
      continue;
    }

    const code = text.charCodeAt(i);
    if (currentSubset === "B" && code < 32) {
      indices.push(CODE_A_SWITCH);
      currentSubset = "A";
      subsetsUsedSet.add("A");
    } else if (currentSubset === "A" && code >= 96) {
      indices.push(CODE_B_SWITCH);
      currentSubset = "B";
      subsetsUsedSet.add("B");
    }

    indices.push(
      currentSubset === "A"
        ? encodeCharInSubsetA(code)
        : encodeCharInSubsetB(code),
    );
    i++;
  }

  const checksum = computeCode128ChecksumFromIndices(indices);
  indices.push(checksum);
  indices.push(STOP_CODE);

  const totalModules = (indices.length - 1) * 11 + 13;

  return {
    indices,
    checksum,
    totalModules,
    subsetsUsed: Array.from(subsetsUsedSet),
  };
}

/**
 * Gera uma string SVG pura e autocontida para o código de barras Code 128.
 * Aplica zona silenciosa mínima de 10 módulos e largura mínima de módulo >= 1.
 */
export function generateCode128Svg(
  text: string,
  options: Code128SvgOptions = {},
): string {
  const height = Math.max(options.height ?? 50, 10);
  const moduleWidth = Math.max(options.moduleWidth ?? 2, MIN_MODULE_WIDTH);
  const quietZone = Math.max(
    options.quietZone ?? MIN_QUIET_ZONE_MODULES,
    MIN_QUIET_ZONE_MODULES,
  );
  const showText = options.showText ?? false;
  const textFontSize = options.textFontSize ?? 14;
  const mode = options.mode ?? "auto";

  const { indices } =
    mode === "B" ? encodeCode128B(text) : encodeCode128Auto(text);

  let currentModule = quietZone;
  const rects: string[] = [];

  for (const patternIndex of indices) {
    const pattern = CODE128_PATTERNS[patternIndex];
    if (!pattern) {
      throw new Error(`Padrão Code 128 inválido para índice ${patternIndex}`);
    }

    let isBar = true;
    for (let j = 0; j < pattern.length; j++) {
      const barModules = parseInt(pattern[j], 10);
      if (isBar) {
        const x = currentModule * moduleWidth;
        const w = barModules * moduleWidth;
        rects.push(
          `<rect x="${x}" y="0" width="${w}" height="${height}" fill="#000000" />`,
        );
      }
      currentModule += barModules;
      isBar = !isBar;
    }
  }

  const totalWidth = (currentModule + quietZone) * moduleWidth;
  const totalHeight = showText ? height + textFontSize + 8 : height;

  const textElement = showText
    ? `<text x="${totalWidth / 2}" y="${height + textFontSize + 4}" text-anchor="middle" font-family="Consolas, 'Liberation Mono', Monaco, Courier, monospace" font-size="${textFontSize}" fill="#000000">${escapeXml(text)}</text>`
    : "";

  return `<svg viewBox="0 0 ${totalWidth} ${totalHeight}" width="${totalWidth}" height="${totalHeight}" xmlns="http://www.w3.org/2000/svg" preserveAspectRatio="none"><rect width="${totalWidth}" height="${totalHeight}" fill="#ffffff" />${rects.join("")}${textElement}</svg>`;
}

function escapeXml(unsafe: string): string {
  return unsafe
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}
