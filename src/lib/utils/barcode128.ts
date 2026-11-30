/**
 * Motor de Geração de Código 128 (Subconjunto B) em TypeScript Puro (ADR-0020)
 *
 * Características:
 * - 100% vetorial (SVG) sem dependências externas.
 * - Subconjunto B: caracteres ASCII 32 a 126.
 * - Cálculo determinístico de checksum Módulo 103.
 * - Zona de silêncio (Quiet Zone) mínima de 10 módulos à esquerda e à direita.
 * - Alto contraste e renderização nítida para impressoras térmicas e convencionais.
 */

export interface Code128SvgOptions {
  height?: number; // Altura em pixels/unidades SVG (padrão: 50)
  moduleWidth?: number; // Largura do módulo em pixels (padrão: 2)
  quietZone?: number; // Módulos de margem lateral (padrão: 10, mínimo: 10)
  showText?: boolean; // Se renderiza o texto humano legível abaixo das barras
  textFontSize?: number; // Tamanho da fonte do texto legível (padrão: 14)
}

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

export const START_CODE_B = 104;
export const STOP_CODE = 106;

/**
 * Calcula o caractere de verificação (checksum) Módulo 103 para Code 128B.
 */
export function computeCode128BChecksum(text: string): number {
  if (text.length === 0) {
    throw new Error("Texto para código de barras não pode ser vazio.");
  }

  let sum = START_CODE_B;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 32 || code > 126) {
      throw new Error(
        `Caractere inválido '${text[i]}' (ASCII ${code}) para Code 128B. Permitidos apenas ASCII 32 a 126.`,
      );
    }
    const val = code - 32;
    sum += (i + 1) * val;
  }

  return sum % 103;
}

/**
 * Codifica o texto em uma sequência completa de índices de símbolos Code 128B.
 */
export function encodeCode128B(text: string): {
  indices: number[];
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

  return { indices, totalModules };
}

/**
 * Gera uma string SVG pura e autocontida para o código de barras Code 128B.
 */
export function generateCode128Svg(
  text: string,
  options: Code128SvgOptions = {},
): string {
  const height = options.height ?? 50;
  const moduleWidth = options.moduleWidth ?? 2;
  const quietZone = Math.max(options.quietZone ?? 10, 10);
  const showText = options.showText ?? false;
  const textFontSize = options.textFontSize ?? 14;

  const { indices } = encodeCode128B(text);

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
