import JsBarcode from 'jsbarcode';

export interface LabelProduct {
  name: string;
  barcode: string;
  price: number;
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function renderBarcodeSvg(barcode: string): string {
  const safeBarcode = escapeHtml(barcode);
  if (typeof document === 'undefined' || !barcode.trim()) {
    return `<div class="barcode-fallback">${safeBarcode}</div>`;
  }
  try {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('class', 'barcode');
    JsBarcode(svg, barcode, {
      format: 'CODE128',
      width: 1.5,
      height: 30,
      displayValue: true,
      fontSize: 10,
      margin: 0,
      xmlDocument: document,
    });
    return svg.outerHTML;
  } catch {
    return `<div class="barcode-fallback">${safeBarcode}</div>`;
  }
}

export function buildLabelHTML(products: LabelProduct[], copies: number = 1): string {
  const safeCopies = Math.max(1, Math.min(500, Math.floor(copies) || 1));
  const labels = products.flatMap((p) => {
    const svgMarkup = renderBarcodeSvg(String(p.barcode ?? ''));
    const safeName = escapeHtml(String(p.name ?? ''));
    const priceText = Number(p.price ?? 0).toFixed(2);
    return Array.from({ length: safeCopies }, () => `
      <div class="label">
        <div class="label-name">${safeName}</div>
        ${svgMarkup}
        <div class="label-price">${priceText} ج.م</div>
      </div>
    `);
  });

  return `<!DOCTYPE html>
<html dir="rtl"><head>
<meta charset="utf-8">
<style>
  @page { size: 50mm 25mm; margin: 0; }
  body { margin: 0; font-family: Arial, sans-serif; }
  .label {
    width: 50mm; height: 25mm;
    display: flex; flex-direction: column;
    align-items: center; justify-content: center;
    page-break-after: always; padding: 1mm;
    box-sizing: border-box;
  }
  .label-name { font-size: 8pt; font-weight: bold; text-align: center; max-width: 100%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .barcode { max-width: 44mm; height: 12mm; }
  .barcode-fallback { font-family: monospace; font-size: 9pt; letter-spacing: 0.08em; padding: 2mm 0; }
  .label-price { font-size: 10pt; font-weight: bold; }
</style>
</head><body>
${labels.join('')}
</body></html>`;
}
