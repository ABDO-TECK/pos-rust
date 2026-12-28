/**
 * Pure Canvas2D rasterizer for crisp Arabic RTL receipts, purchase invoices,
 * and CODE128B barcode labels sent directly to the native Rust print engine.
 * Zero external runtime dependencies.
 */

import type { LabelProduct } from './barcodeLabelBuilder'

export interface RasterBitmap {
  width: number
  height: number
  format: 'mono1'
  pixels_base64: string
  paper_width_mm: number
}

export interface PrintReceiptSettings {
  storeName?: string
  storeLogo?: string | null
  taxEnabled?: boolean
  taxRate?: number
}

export interface PrintReceiptOptions {
  hidePrices?: boolean
  hideQuantities?: boolean
}

const AR = 'ar-EG-u-nu-latn'

const PAYMENT_LABELS: Record<string, string> = {
  cash: 'نقدي',
  card: 'بطاقة ائتمان',
  vodafone_cash: 'فودافون كاش',
  instapay: 'انستاباي',
  other_wallet: 'محفظة إلكترونية',
  credit: 'آجل',
}

function num(value: unknown): number {
  const n = Number(value ?? 0)
  return Number.isFinite(n) ? n : 0
}

function fmtMoney(value: unknown): string {
  return new Intl.NumberFormat(AR, {
    style: 'currency',
    currency: 'EGP',
    minimumFractionDigits: 0,
    maximumFractionDigits: 2,
  }).format(num(value))
}

function fmtNum(value: unknown, maxDigits = 2): string {
  return new Intl.NumberFormat(AR, {
    minimumFractionDigits: 0,
    maximumFractionDigits: maxDigits,
  }).format(num(value))
}

function fmtDate(d: string | number | Date | null | undefined): string {
  if (!d) return ''
  try {
    return new Intl.DateTimeFormat(AR, {
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
    }).format(new Date(d))
  } catch {
    return ''
  }
}

function fmtTime(d: string | number | Date | null | undefined): string {
  if (!d) return ''
  try {
    return new Intl.DateTimeFormat(AR, {
      hour: 'numeric',
      minute: '2-digit',
      hour12: true,
    }).format(new Date(d))
  } catch {
    return ''
  }
}

function paperSpec(paperSize: string): { width: number; mm: number; scale: number } {
  const norm = paperSize.trim().toLowerCase()
  if (norm === '58mm') return { width: 384, mm: 58, scale: 0.72 }
  if (norm === 'a4') return { width: 1240, mm: 210, scale: 1.9 }
  return { width: 576, mm: 80, scale: 1 }
}

function imageDataToMono1Base64(imageData: ImageData): string {
  const { width, height, data } = imageData
  const rowBytes = Math.ceil(width / 8)
  const mono = new Uint8Array(rowBytes * height)
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const idx = (y * width + x) * 4
      const a = data[idx + 3]
      if (a < 64) continue
      const r = (data[idx] * a + 255 * (255 - a)) / 255
      const g = (data[idx + 1] * a + 255 * (255 - a)) / 255
      const b = (data[idx + 2] * a + 255 * (255 - a)) / 255
      const luma = 0.299 * r + 0.587 * g + 0.114 * b
      if (luma < 176) {
        mono[y * rowBytes + (x >> 3)] |= 0x80 >> (x & 7)
      }
    }
  }
  let binary = ''
  const chunk = 0x8000
  for (let i = 0; i < mono.length; i += chunk) {
    binary += String.fromCharCode(...mono.subarray(i, i + chunk))
  }
  return btoa(binary)
}

function wrapText(ctx: CanvasRenderingContext2D, text: string, maxWidth: number): string[] {
  const clean = text.trim()
  if (!clean) return ['']
  const words = clean.split(/\s+/)
  const lines: string[] = []
  let current = ''
  for (const word of words) {
    const candidate = current ? `${current} ${word}` : word
    if (ctx.measureText(candidate).width <= maxWidth || !current) {
      current = candidate
    } else {
      lines.push(current)
      current = word
    }
  }
  if (current) lines.push(current)
  return lines
}

function loadSafeImage(src: string | null | undefined): Promise<HTMLImageElement | null> {
  if (!src || !/^data:image\/(?:png|jpeg|webp);base64,/i.test(src.trim())) {
    return Promise.resolve(null)
  }
  return new Promise((resolve) => {
    const img = new Image()
    img.onload = () => resolve(img)
    img.onerror = () => resolve(null)
    img.src = src.trim()
  })
}

function makeCanvas(width: number, height: number): { canvas: HTMLCanvasElement; ctx: CanvasRenderingContext2D } {
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = Math.max(1, Math.ceil(height))
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('تعذر تهيئة محرك رسم الفاتورة')
  ctx.fillStyle = '#ffffff'
  ctx.fillRect(0, 0, canvas.width, canvas.height)
  ctx.fillStyle = '#000000'
  ctx.direction = 'rtl'
  ctx.textBaseline = 'top'
  return { canvas, ctx }
}

interface DrawRow {
  label: string
  value: string
  bold?: boolean
  large?: boolean
  ruleTop?: boolean
  ruleBottom?: boolean
}

function drawReceiptInternal(
  ctx: CanvasRenderingContext2D,
  measureOnly: boolean,
  width: number,
  scale: number,
  logo: HTMLImageElement | null,
  header: { storeName: string; title: string; meta: Array<[string, string]> },
  columns: { showQty: boolean; showPrice: boolean; priceLabel: string },
  items: Array<{ idx: string; name: string; qty: string; price: string; total: string }>,
  totals: DrawRow[],
  footer: string,
): number {
  const pad = Math.round(16 * scale)
  const innerW = width - pad * 2
  const fontFamily = "'Tajawal', 'Segoe UI', Tahoma, Arial, sans-serif"
  const fBase = Math.round(19 * scale)
  const fSmall = Math.round(16 * scale)
  const fTitle = Math.round(28 * scale)
  const fSub = Math.round(20 * scale)
  const fGrand = Math.round(24 * scale)
  const lineGap = Math.round(7 * scale)

  let y = pad

  // Logo
  if (logo && logo.width > 0 && logo.height > 0) {
    const maxH = Math.round(80 * scale)
    const maxW = Math.round(180 * scale)
    const ratio = Math.min(maxW / logo.width, maxH / logo.height, 1)
    const dw = Math.round(logo.width * ratio)
    const dh = Math.round(logo.height * ratio)
    if (!measureOnly) {
      ctx.drawImage(logo, (width - dw) / 2, y, dw, dh)
    }
    y += dh + Math.round(10 * scale)
  }

  // Store name & title
  ctx.font = `800 ${fTitle}px ${fontFamily}`
  ctx.textAlign = 'center'
  for (const line of wrapText(ctx, header.storeName, innerW)) {
    if (!measureOnly) ctx.fillText(line, width / 2, y)
    y += fTitle + lineGap
  }
  ctx.font = `700 ${fSub}px ${fontFamily}`
  if (!measureOnly) ctx.fillText(header.title, width / 2, y)
  y += fSub + Math.round(10 * scale)

  // Header separator
  if (!measureOnly) {
    ctx.fillRect(pad, y, innerW, Math.max(2, Math.round(2 * scale)))
  }
  y += Math.round(10 * scale)

  // Meta rows
  ctx.font = `600 ${fSmall}px ${fontFamily}`
  for (const [left, right] of header.meta) {
    if (!measureOnly) {
      ctx.textAlign = 'right'
      ctx.fillText(left, width - pad, y)
      if (right) {
        ctx.textAlign = 'left'
        ctx.fillText(right, pad, y)
      }
    }
    y += fSmall + lineGap
  }
  y += Math.round(6 * scale)

  // Items table columns (from right to left in RTL)
  const colIdxW = Math.round(innerW * 0.08)
  const colTotalW = columns.showPrice ? Math.round(innerW * 0.2) : 0
  const colPriceW = columns.showPrice ? Math.round(innerW * 0.17) : 0
  const colQtyW = columns.showQty ? Math.round(innerW * 0.16) : 0
  const colNameW = innerW - colIdxW - colQtyW - colPriceW - colTotalW

  const drawHLine = (yy: number, h = Math.max(1, Math.round(1.5 * scale))) => {
    if (!measureOnly) ctx.fillRect(pad, yy, innerW, h)
  }

  // Column centers (right-to-left)
  let curRight = width - pad
  const xIdxRight = curRight
  curRight -= colIdxW
  const xNameRight = curRight
  curRight -= colNameW
  const xQtyRight = curRight
  curRight -= colQtyW
  const xPriceRight = curRight
  curRight -= colPriceW
  const xTotalRight = curRight

  const headerH = fSmall + Math.round(14 * scale)
  drawHLine(y, Math.max(2, Math.round(2 * scale)))
  ctx.font = `800 ${fSmall}px ${fontFamily}`
  ctx.textAlign = 'center'
  if (!measureOnly) {
    ctx.fillText('#', xIdxRight - colIdxW / 2, y + Math.round(7 * scale))
    ctx.textAlign = 'right'
    ctx.fillText('المنتج', xNameRight - Math.round(6 * scale), y + Math.round(7 * scale))
    ctx.textAlign = 'center'
    if (columns.showQty) ctx.fillText('الكمية', xQtyRight - colQtyW / 2, y + Math.round(7 * scale))
    if (columns.showPrice) {
      ctx.fillText(columns.priceLabel, xPriceRight - colPriceW / 2, y + Math.round(7 * scale))
      ctx.fillText('الإجمالي', xTotalRight - colTotalW / 2, y + Math.round(7 * scale))
    }
  }
  y += headerH
  drawHLine(y, Math.max(2, Math.round(2 * scale)))

  // Rows
  ctx.font = `600 ${fBase}px ${fontFamily}`
  for (const item of items) {
    const nameLines = wrapText(ctx, item.name, colNameW - Math.round(12 * scale))
    const rowH = Math.max(1, nameLines.length) * (fBase + Math.round(4 * scale)) + Math.round(10 * scale)
    const textTop = y + Math.round(5 * scale)
    const midY = y + Math.round((rowH - fBase) / 2)
    if (!measureOnly) {
      ctx.textAlign = 'center'
      ctx.fillText(item.idx, xIdxRight - colIdxW / 2, midY)
      ctx.textAlign = 'right'
      nameLines.forEach((line, i) => {
        ctx.fillText(line, xNameRight - Math.round(6 * scale), textTop + i * (fBase + Math.round(4 * scale)))
      })
      ctx.textAlign = 'center'
      if (columns.showQty) ctx.fillText(item.qty, xQtyRight - colQtyW / 2, midY)
      if (columns.showPrice) {
        ctx.fillText(item.price, xPriceRight - colPriceW / 2, midY)
        ctx.fillText(item.total, xTotalRight - colTotalW / 2, midY)
      }
      // Subtle row separator
      drawHLine(y + rowH, 1)
    }
    y += rowH
  }

  y += Math.round(10 * scale)

  // Totals
  for (const row of totals) {
    if (row.ruleTop) {
      drawHLine(y, Math.max(2, Math.round(2 * scale)))
      y += Math.round(8 * scale)
    }
    const fontSize = row.large ? fGrand : fBase
    ctx.font = `${row.bold || row.large ? 800 : 600} ${fontSize}px ${fontFamily}`
    if (!measureOnly) {
      ctx.textAlign = 'right'
      ctx.fillText(row.label, width - pad, y)
      ctx.textAlign = 'left'
      ctx.fillText(row.value, pad, y)
    }
    y += fontSize + Math.round(8 * scale)
    if (row.ruleBottom) {
      drawHLine(y, Math.max(2, Math.round(2 * scale)))
      y += Math.round(8 * scale)
    }
  }

  if (footer) {
    y += Math.round(8 * scale)
    drawHLine(y, Math.max(1, Math.round(1.5 * scale)))
    y += Math.round(12 * scale)
    ctx.font = `700 ${fSmall}px ${fontFamily}`
    ctx.textAlign = 'center'
    for (const line of wrapText(ctx, footer, innerW)) {
      if (!measureOnly) ctx.fillText(line, width / 2, y)
      y += fSmall + lineGap
    }
  }

  return y + pad
}

/** Renders a POS sale receipt to a crisp monochrome raster bitmap. */
export async function renderReceiptToMono1(
  invoice: Sale & { cashier_name?: string; amount_paid?: number; change_due?: number; items_count?: number },
  change = 0,
  settings: PrintReceiptSettings = {},
  paperSize = '80mm',
  options: PrintReceiptOptions = {},
): Promise<RasterBitmap> {
  const { width, mm, scale } = paperSpec(paperSize)
  const logo = await loadSafeImage(settings.storeLogo)
  const payLabel = PAYMENT_LABELS[invoice.payment_method] ?? String(invoice.payment_method ?? '')
  const changeAmt = invoice.change_due ?? change
  const showQty = !options.hideQuantities
  const showPrice = !options.hidePrices

  const meta: Array<[string, string]> = [
    [`التاريخ: ${fmtDate(invoice.created_at)}`, `الدفع: ${payLabel}`],
    [`الوقت: ${fmtTime(invoice.created_at)}`, `الكاشير: ${invoice.cashier_name ?? ''}`],
  ]
  if (invoice.customer_name && String(invoice.customer_name).trim()) {
    meta.push([`العميل: ${String(invoice.customer_name).trim()}`, ''])
  }

  const items = (invoice.items ?? []).map((item, idx) => {
    const qty = num(item.quantity)
    const unitType = item.unit_type ?? (num(item.sell_by_weight) === 1 ? 'weight' : 'piece')
    const qtyStr = unitType === 'weight'
      ? `${qty.toFixed(3)} كجم`
      : unitType === 'liter'
        ? `${qty.toFixed(2)} لتر`
        : fmtNum(qty)
    const rawName = String(item.product_name ?? item.name ?? '')
    const sizeName = String(item.size_name ?? '').trim()
    const name = sizeName && !rawName.toLowerCase().includes(sizeName.toLowerCase())
      ? `${rawName} (${sizeName})`
      : rawName
    const unitPrice = num(item.price ?? item.unit_price)
    return {
      idx: String(idx + 1),
      name,
      qty: qtyStr,
      price: fmtNum(unitPrice),
      total: fmtNum(unitPrice * qty),
    }
  })

  const totals: DrawRow[] = []
  if (showPrice) {
    totals.push({ label: 'المجموع الجزئي', value: fmtMoney(invoice.subtotal ?? invoice.total_amount) })
    if (num(invoice.discount) > 0) {
      totals.push({ label: 'الخصم', value: `- ${fmtMoney(invoice.discount)}` })
    }
    if (settings.taxEnabled !== false && num(invoice.tax) > 0) {
      totals.push({
        label: `الضريبة (${fmtNum(settings.taxRate ?? 15)}%)`,
        value: fmtMoney(invoice.tax),
      })
    }
    if (num(invoice.shipping_cost) > 0) {
      totals.push({ label: 'تكلفة الشحن', value: fmtMoney(invoice.shipping_cost) })
    }
    totals.push({
      label: 'الإجمالي',
      value: fmtMoney(invoice.total ?? invoice.net_amount),
      large: true,
      bold: true,
      ruleTop: true,
      ruleBottom: true,
    })
    if (invoice.payment_method === 'cash') {
      totals.push({ label: 'المدفوع', value: fmtMoney(invoice.amount_paid ?? invoice.paid_amount) })
      totals.push({ label: 'الباقي', value: fmtMoney(changeAmt) })
    } else if (invoice.payment_method === 'credit') {
      const paid = num(invoice.amount_paid ?? invoice.paid_amount)
      const due = num(invoice.amount_due ?? invoice.due_amount ?? (num(invoice.total ?? invoice.net_amount) - paid))
      if (paid > 0) totals.push({ label: 'عربون مدفوع', value: fmtMoney(paid) })
      totals.push({ label: 'متبقي آجلاً', value: fmtMoney(due), bold: true })
    }
  }

  const header = {
    storeName: settings.storeName ?? 'نظام نقاط البيع',
    title: `فاتورة رقم #${invoice.id}`,
    meta,
  }
  const columns = { showQty, showPrice, priceLabel: 'السعر' }
  const footer = 'شكراً لزيارتكم — نتمنى لكم تجربة ممتعة'

  const { ctx: measureCtx } = makeCanvas(width, 64)
  const height = drawReceiptInternal(measureCtx, true, width, scale, logo, header, columns, items, totals, footer)
  const { ctx } = makeCanvas(width, height)
  drawReceiptInternal(ctx, false, width, scale, logo, header, columns, items, totals, footer)

  return {
    width,
    height: Math.ceil(height),
    format: 'mono1',
    pixels_base64: imageDataToMono1Base64(ctx.getImageData(0, 0, width, Math.ceil(height))),
    paper_width_mm: mm,
  }
}

/** Renders a purchase invoice to a crisp monochrome raster bitmap. */
export async function renderPurchaseReceiptToMono1(
  invoice: PurchaseInvoice & { items_count?: number },
  settings: PrintReceiptSettings = {},
  paperSize = '80mm',
  options: PrintReceiptOptions = {},
): Promise<RasterBitmap> {
  const { width, mm, scale } = paperSpec(paperSize)
  const logo = await loadSafeImage(settings.storeLogo)
  const showQty = !options.hideQuantities
  const showPrice = !options.hidePrices

  const meta: Array<[string, string]> = [
    [`التاريخ: ${fmtDate(invoice.created_at)}`, `الوقت: ${fmtTime(invoice.created_at)}`],
    [`المورد: ${invoice.supplier_name ?? ''}`, ''],
  ]

  const items = (invoice.items ?? []).map((item, idx) => {
    const qty = num(item.quantity)
    const unitType = item.unit_type ?? (num(item.sell_by_weight) === 1 ? 'weight' : 'piece')
    const qtyStr = unitType === 'weight'
      ? `${qty.toFixed(3)} كجم`
      : unitType === 'liter'
        ? `${qty.toFixed(2)} لتر`
        : fmtNum(qty)
    const rawName = String(item.product_name ?? item.name ?? '')
    const name = item.size_name ? `${rawName} (${item.size_name})` : rawName
    const unitCost = num(item.cost ?? item.unit_cost)
    return {
      idx: String(idx + 1),
      name,
      qty: qtyStr,
      price: fmtNum(unitCost),
      total: fmtNum(unitCost * qty),
    }
  })

  const subtotal = (invoice.items ?? []).reduce(
    (sum, item) => sum + num(item.quantity) * num(item.cost ?? item.unit_cost),
    0,
  )
  const totals: DrawRow[] = []
  if (showPrice) {
    totals.push({ label: 'إجمالي الأصناف', value: fmtMoney(subtotal) })
    if (num(invoice.discount) > 0) {
      totals.push({ label: 'خصم المورد', value: `- ${fmtMoney(invoice.discount)}` })
    }
    if (num(invoice.shipping_cost) > 0) {
      totals.push({ label: 'تكلفة الشحن', value: fmtMoney(invoice.shipping_cost) })
    }
    totals.push({
      label: 'الإجمالي',
      value: fmtMoney(invoice.total),
      large: true,
      bold: true,
      ruleTop: true,
      ruleBottom: true,
    })
  }

  const header = {
    storeName: settings.storeName ?? 'نظام نقاط البيع',
    title: `فاتورة مشتريات #${invoice.id}`,
    meta,
  }
  const columns = { showQty, showPrice, priceLabel: 'التكلفة' }
  const { ctx: measureCtx } = makeCanvas(width, 64)
  const height = drawReceiptInternal(measureCtx, true, width, scale, logo, header, columns, items, totals, '')
  const { ctx } = makeCanvas(width, height)
  drawReceiptInternal(ctx, false, width, scale, logo, header, columns, items, totals, '')

  return {
    width,
    height: Math.ceil(height),
    format: 'mono1',
    pixels_base64: imageDataToMono1Base64(ctx.getImageData(0, 0, width, Math.ceil(height))),
    paper_width_mm: mm,
  }
}

// Standard Code 128B patterns (widths of alternating bar/space modules).
const CODE128_PATTERNS: readonly string[] = [
  '212222', '222122', '222221', '121223', '121322', '131222', '122213', '122312', '132212', '221213',
  '221312', '231212', '112232', '122132', '122231', '113222', '123122', '123221', '223211', '221132',
  '221231', '213212', '223112', '312131', '311222', '321122', '321221', '312212', '322112', '322211',
  '212123', '212321', '232121', '111323', '131123', '131321', '112313', '132113', '132311', '211313',
  '231113', '231311', '112133', '112331', '132131', '113123', '113321', '133121', '313121', '211331',
  '231131', '213113', '213311', '213131', '311123', '311321', '331121', '312113', '312311', '332111',
  '314111', '221411', '431111', '111224', '111422', '121124', '121421', '141122', '141221', '112214',
  '112412', '122114', '122411', '142112', '142211', '241211', '221114', '413111', '241112', '134111',
  '111242', '121142', '121241', '114212', '124112', '124211', '411212', '421112', '421211', '212141',
  '214121', '412121', '111143', '111341', '131141', '114113', '114311', '411113', '411311', '113141',
  '114131', '311141', '411131', '211412', '211214', '211232', '2331112',
]

function encodeCode128B(value: string): string {
  const safe = value.replace(/[^\x20-\x7E]/g, '') || '0'
  const codes = [104] // Start B
  let checksum = 104
  for (let i = 0; i < safe.length; i++) {
    const code = safe.charCodeAt(i) - 32
    codes.push(code)
    checksum += code * (i + 1)
  }
  codes.push(checksum % 103)
  codes.push(106) // Stop
  return codes.map((c) => CODE128_PATTERNS[c] ?? '').join('')
}

/** Renders barcode labels with product name, price, and pixel-sharp Code 128B bars. */
export function renderBarcodeLabelsToMono1(
  products: LabelProduct[],
  copies = 1,
): RasterBitmap {
  const labelW = 400
  const labelH = 220
  const expanded: LabelProduct[] = []
  const count = Math.max(1, Math.min(100, Math.trunc(copies)))
  for (const p of products) {
    for (let i = 0; i < count; i++) expanded.push(p)
  }
  const totalH = Math.max(labelH, expanded.length * (labelH + 16))
  const { ctx } = makeCanvas(labelW, totalH)
  const fontFamily = "'Tajawal', 'Segoe UI', Tahoma, Arial, sans-serif"

  expanded.forEach((product, idx) => {
    const top = idx * (labelH + 16)
    ctx.fillStyle = '#000000'
    ctx.textAlign = 'center'
    ctx.font = `700 20px ${fontFamily}`
    const title = product.name.length > 28 ? `${product.name.slice(0, 28)}…` : product.name
    ctx.fillText(title, labelW / 2, top + 12)

    const barcode = String(product.barcode || '')
    const pattern = encodeCode128B(barcode)
    let modules = 0
    for (const ch of pattern) modules += Number(ch)
    const barUnit = Math.max(1, Math.floor((labelW - 48) / Math.max(1, modules)))
    const barTotalW = modules * barUnit
    let x = Math.floor((labelW - barTotalW) / 2)
    for (let i = 0; i < pattern.length; i++) {
      const w = Number(pattern[i]) * barUnit
      if (i % 2 === 0) {
        ctx.fillRect(x, top + 48, w, 92)
      }
      x += w
    }

    ctx.font = `700 18px monospace`
    ctx.fillText(barcode, labelW / 2, top + 146)

    if (product.price !== undefined && product.price !== null) {
      ctx.font = `800 22px ${fontFamily}`
      ctx.fillText(fmtMoney(product.price), labelW / 2, top + 178)
    }

    if (idx < expanded.length - 1) {
      ctx.fillRect(24, top + labelH + 6, labelW - 48, 1)
    }
  })

  return {
    width: labelW,
    height: totalH,
    format: 'mono1',
    pixels_base64: imageDataToMono1Base64(ctx.getImageData(0, 0, labelW, totalH)),
    paper_width_mm: 50,
  }
}

/** Renders a customer or supplier ledger statement directly to a crisp mono1 bitmap. */
export interface LedgerStatementPrintData {
  title: string
  partyLabel: string
  partyName: string
  partyPhone?: string | null
  partyAddress?: string | null
  totalDebit: number
  totalCredit: number
  finalBalance: number
  balanceLabel: string
  entries: Array<{
    date?: string | null
    description?: string | null
    debit?: number | string | null
    credit?: number | string | null
    balance?: number | string | null
  }>
}

function drawLedgerStatementInternal(
  ctx: CanvasRenderingContext2D,
  measureOnly: boolean,
  width: number,
  scale: number,
  logo: HTMLImageElement | null,
  data: LedgerStatementPrintData,
  storeName: string,
): number {
  const pad = Math.round(22 * scale)
  const innerW = width - pad * 2
  const fontFamily = "'Tajawal', 'Segoe UI', Tahoma, Arial, sans-serif"
  const fTitle = Math.round(26 * scale)
  const fSub = Math.round(18 * scale)
  const fBase = Math.round(15 * scale)
  const fSmall = Math.round(13 * scale)
  const fSummaryVal = Math.round(17 * scale)
  const lineGap = Math.round(6 * scale)

  const drawHLine = (yy: number, h = Math.max(1, Math.round(1.5 * scale))) => {
    if (!measureOnly) ctx.fillRect(pad, yy, innerW, h)
  }

  let y = pad

  // Logo
  if (logo && logo.width > 0 && logo.height > 0) {
    const maxH = Math.round(64 * scale)
    const maxW = Math.round(140 * scale)
    const ratio = Math.min(maxW / logo.width, maxH / logo.height, 1)
    const dw = Math.round(logo.width * ratio)
    const dh = Math.round(logo.height * ratio)
    if (!measureOnly) ctx.drawImage(logo, (width - dw) / 2, y, dw, dh)
    y += dh + Math.round(8 * scale)
  }

  // Store name & title
  ctx.font = `800 ${fTitle}px ${fontFamily}`
  ctx.textAlign = 'center'
  for (const line of wrapText(ctx, storeName, innerW)) {
    if (!measureOnly) ctx.fillText(line, width / 2, y)
    y += fTitle + lineGap
  }
  ctx.font = `700 ${fSub}px ${fontFamily}`
  if (!measureOnly) ctx.fillText(data.title, width / 2, y)
  y += fSub + Math.round(10 * scale)

  drawHLine(y, Math.max(2, Math.round(2 * scale)))
  y += Math.round(10 * scale)

  // Party metadata
  ctx.font = `700 ${fBase}px ${fontFamily}`
  const metaRows: Array<[string, string]> = [
    [`${data.partyLabel}: ${data.partyName}`, `التاريخ: ${fmtDate(new Date())}`],
  ]
  if (data.partyPhone?.trim()) {
    metaRows.push([`الهاتف: ${data.partyPhone.trim()}`, `الوقت: ${fmtTime(new Date())}`])
  }
  if (data.partyAddress?.trim()) {
    metaRows.push([`العنوان: ${data.partyAddress.trim()}`, ''])
  }
  for (const [rightText, leftText] of metaRows) {
    if (!measureOnly) {
      ctx.textAlign = 'right'
      ctx.fillText(rightText, width - pad, y)
      if (leftText) {
        ctx.textAlign = 'left'
        ctx.fillText(leftText, pad, y)
      }
    }
    y += fBase + lineGap
  }
  y += Math.round(8 * scale)

  // 3 Summary boxes
  const boxGap = Math.round(10 * scale)
  const boxW = Math.floor((innerW - boxGap * 2) / 3)
  const boxH = fSmall + fSummaryVal + Math.round(22 * scale)
  const summaryBoxes = [
    { label: 'إجمالي المدين', value: fmtMoney(data.totalDebit) },
    { label: 'إجمالي الدائن', value: fmtMoney(data.totalCredit) },
    { label: data.balanceLabel, value: fmtMoney(Math.abs(data.finalBalance)) },
  ]
  if (!measureOnly) {
    ctx.lineWidth = Math.max(1.5, 1.5 * scale)
    ctx.strokeStyle = '#000000'
    summaryBoxes.forEach((box, i) => {
      const bx = width - pad - (i + 1) * boxW - i * boxGap
      ctx.strokeRect(bx, y, boxW, boxH)
      ctx.textAlign = 'center'
      ctx.font = `600 ${fSmall}px ${fontFamily}`
      ctx.fillText(box.label, bx + boxW / 2, y + Math.round(7 * scale))
      ctx.font = `800 ${fSummaryVal}px ${fontFamily}`
      ctx.fillText(box.value, bx + boxW / 2, y + fSmall + Math.round(12 * scale))
    })
  }
  y += boxH + Math.round(14 * scale)

  // Entries table (RTL: التاريخ | البيان | مدين | دائن | الرصيد)
  const colDateW = Math.round(innerW * 0.17)
  const colDescW = Math.round(innerW * 0.37)
  const colDebitW = Math.round(innerW * 0.15)
  const colCreditW = Math.round(innerW * 0.15)
  const colBalW = innerW - colDateW - colDescW - colDebitW - colCreditW

  let curRight = width - pad
  const xDateR = curRight
  curRight -= colDateW
  const xDescR = curRight
  curRight -= colDescW
  const xDebitR = curRight
  curRight -= colDebitW
  const xCreditR = curRight
  curRight -= colCreditW
  const xBalR = curRight

  const headerH = fSmall + Math.round(14 * scale)
  drawHLine(y, Math.max(2, Math.round(2 * scale)))
  ctx.font = `800 ${fSmall}px ${fontFamily}`
  if (!measureOnly) {
    const ty = y + Math.round(7 * scale)
    ctx.textAlign = 'center'
    ctx.fillText('التاريخ', xDateR - colDateW / 2, ty)
    ctx.textAlign = 'right'
    ctx.fillText('البيان', xDescR - Math.round(6 * scale), ty)
    ctx.textAlign = 'center'
    ctx.fillText('مدين', xDebitR - colDebitW / 2, ty)
    ctx.fillText('دائن', xCreditR - colCreditW / 2, ty)
    ctx.fillText('الرصيد', xBalR - colBalW / 2, ty)
  }
  y += headerH
  drawHLine(y, Math.max(2, Math.round(2 * scale)))

  ctx.font = `600 ${fSmall}px ${fontFamily}`
  if (data.entries.length === 0) {
    const emptyH = fBase + Math.round(20 * scale)
    if (!measureOnly) {
      ctx.textAlign = 'center'
      ctx.fillText('لا توجد حركات مسجّلة في هذا الحساب', width / 2, y + Math.round(10 * scale))
    }
    y += emptyH
  } else {
    for (const entry of data.entries) {
      const descText = (entry.description ?? '—').trim() || '—'
      const descLines = wrapText(ctx, descText, colDescW - Math.round(10 * scale))
      const dateStr = fmtDate(entry.date) || '—'
      const debitVal = num(entry.debit)
      const creditVal = num(entry.credit)
      const balVal = num(entry.balance)
      const rowH = Math.max(1, descLines.length) * (fSmall + Math.round(4 * scale)) + Math.round(10 * scale)
      const textTop = y + Math.round(5 * scale)
      const midY = y + Math.round((rowH - fSmall) / 2)

      if (!measureOnly) {
        ctx.textAlign = 'center'
        ctx.fillText(dateStr, xDateR - colDateW / 2, midY)
        ctx.textAlign = 'right'
        descLines.forEach((line, idx) => {
          ctx.fillText(line, xDescR - Math.round(6 * scale), textTop + idx * (fSmall + Math.round(4 * scale)))
        })
        ctx.textAlign = 'center'
        ctx.fillText(debitVal > 0 ? fmtNum(debitVal) : '-', xDebitR - colDebitW / 2, midY)
        ctx.fillText(creditVal > 0 ? fmtNum(creditVal) : '-', xCreditR - colCreditW / 2, midY)
        ctx.fillText(fmtNum(Math.abs(balVal)), xBalR - colBalW / 2, midY)
        drawHLine(y + rowH, 1)
      }
      y += rowH
    }
  }

  y += Math.round(12 * scale)
  drawHLine(y, Math.max(1, Math.round(1.5 * scale)))
  y += Math.round(10 * scale)
  ctx.font = `600 ${fSmall}px ${fontFamily}`
  ctx.textAlign = 'center'
  const generated = `تم إصدار كشف الحساب بتاريخ ${fmtDate(new Date())} — ${fmtTime(new Date())}`
  if (!measureOnly) ctx.fillText(generated, width / 2, y)
  y += fSmall + pad
  return y
}

/** Renders a customer/supplier account ledger statement to a crisp monochrome raster bitmap. */
export async function renderLedgerStatementToMono1(
  data: LedgerStatementPrintData,
  settings: PrintReceiptSettings = {},
  paperSize = 'A4',
): Promise<RasterBitmap> {
  const { width, mm, scale } = paperSpec(paperSize)
  const logo = await loadSafeImage(settings.storeLogo)
  const storeName = settings.storeName ?? 'نظام نقاط البيع'

  const { ctx: measureCtx } = makeCanvas(width, 64)
  const height = drawLedgerStatementInternal(measureCtx, true, width, scale, logo, data, storeName)
  const { ctx } = makeCanvas(width, height)
  drawLedgerStatementInternal(ctx, false, width, scale, logo, data, storeName)

  return {
    width,
    height: Math.ceil(height),
    format: 'mono1',
    pixels_base64: imageDataToMono1Base64(ctx.getImageData(0, 0, width, Math.ceil(height))),
    paper_width_mm: mm,
  }
}

/** Fallback renderer for arbitrary HTML strings via SVG foreignObject -> Canvas. */
export async function renderHtmlToMono1Fallback(html: string, paperSize = '80mm'): Promise<RasterBitmap> {
  const { width, mm } = paperSpec(paperSize)
  const cleanBody = html
    .replace(/<script[\s\S]*?<\/script>/gi, '')
    .replace(/<!DOCTYPE[^>]*>/gi, '')
    .trim()
  const height = 1000
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">
    <foreignObject width="100%" height="100%">
      <div xmlns="http://www.w3.org/1999/xhtml" dir="rtl" style="background:#fff;color:#000;font-family:Tahoma,Arial,sans-serif;width:${width}px;">
        ${cleanBody}
      </div>
    </foreignObject>
  </svg>`
  const blob = new Blob([svg], { type: 'image/svg+xml;charset=utf-8' })
  const url = URL.createObjectURL(blob)
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image()
      el.onload = () => resolve(el)
      el.onerror = () => reject(new Error('تعذر تحويل المستند للطباعة المباشرة'))
      el.src = url
    })
    const { ctx } = makeCanvas(width, height)
    ctx.drawImage(img, 0, 0, width, height)
    return {
      width,
      height,
      format: 'mono1',
      pixels_base64: imageDataToMono1Base64(ctx.getImageData(0, 0, width, height)),
      paper_width_mm: mm,
    }
  } finally {
    URL.revokeObjectURL(url)
  }
}
