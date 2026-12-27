use std::sync::OnceLock;

use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point};
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, TextDirection};
use krilla::Document;
use pos_core::AppError;

const ARABIC_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/XB-Riyaz.ttf");

const PAGE_W: f32 = 595.28; // A4 width in pt
const PAGE_H: f32 = 841.89; // A4 height in pt
const MARGIN_X: f32 = 34.0;
const CONTENT_W: f32 = PAGE_W - (MARGIN_X * 2.0);
const BOTTOM_LIMIT: f32 = PAGE_H - 48.0;

static ARABIC_FONT: OnceLock<Option<Font>> = OnceLock::new();

fn embedded_font() -> Result<Font, AppError> {
    let cached = ARABIC_FONT.get_or_init(|| Font::new(ARABIC_FONT_BYTES.to_vec().into(), 0));
    cached
        .clone()
        .ok_or_else(|| AppError::Internal("Failed to load embedded Arabic PDF font".to_string()))
}

#[derive(Debug, Clone)]
pub struct LedgerPdfEntry {
    pub date: String,
    pub description: String,
    pub debit: f64,
    pub credit: f64,
    pub balance: f64,
}

#[derive(Debug, Clone)]
pub struct LedgerPdfInput {
    pub store_name: String,
    pub title: String,
    pub party_label: String,
    pub party_name: String,
    pub party_phone: Option<String>,
    pub party_address: Option<String>,
    pub total_debit: f64,
    pub total_credit: f64,
    pub final_balance: f64,
    pub balance_label: String,
    pub generated_at: String,
    pub entries: Vec<LedgerPdfEntry>,
}

fn fill_rect(
    surface: &mut krilla::surface::Surface<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: rgb::Color,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
    if let Some(path) = pb.finish() {
        surface.set_fill(Some(Fill {
            paint: color.into(),
            opacity: NormalizedF32::ONE,
            rule: Default::default(),
        }));
        surface.draw_path(&path);
    }
}

fn draw_rtl(
    surface: &mut krilla::surface::Surface<'_>,
    font: &Font,
    x: f32,
    y: f32,
    size: f32,
    text: &str,
    color: rgb::Color,
) {
    surface.set_fill(Some(Fill {
        paint: color.into(),
        opacity: NormalizedF32::ONE,
        rule: Default::default(),
    }));
    surface.draw_text(
        Point::from_xy(x, y),
        font.clone(),
        size,
        text,
        false,
        TextDirection::RightToLeft,
    );
}

fn draw_ltr(
    surface: &mut krilla::surface::Surface<'_>,
    font: &Font,
    x: f32,
    y: f32,
    size: f32,
    text: &str,
    color: rgb::Color,
) {
    surface.set_fill(Some(Fill {
        paint: color.into(),
        opacity: NormalizedF32::ONE,
        rule: Default::default(),
    }));
    surface.draw_text(
        Point::from_xy(x, y),
        font.clone(),
        size,
        text,
        false,
        TextDirection::LeftToRight,
    );
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn draw_table_header(surface: &mut krilla::surface::Surface<'_>, font: &Font, y: f32) {
    let header_bg = rgb::Color::new(232, 240, 247); // #e8f0f7
    let header_fg = rgb::Color::new(30, 58, 95); // #1e3a5f
    let border = rgb::Color::new(184, 200, 216); // #b8c8d8

    fill_rect(surface, MARGIN_X, y, CONTENT_W, 24.0, header_bg);
    fill_rect(surface, MARGIN_X, y + 23.2, CONTENT_W, 0.8, border);

    // RTL visual column layout (left -> right): Balance | Credit | Debit | Description | Date
    let ty = y + 15.5;
    draw_rtl(surface, font, MARGIN_X + 68.0, ty, 9.5, "الرصيد", header_fg);
    draw_rtl(surface, font, MARGIN_X + 148.0, ty, 9.5, "دائن", header_fg);
    draw_rtl(surface, font, MARGIN_X + 225.0, ty, 9.5, "مدين", header_fg);
    draw_rtl(
        surface,
        font,
        MARGIN_X + 390.0,
        ty,
        9.5,
        "البيان",
        header_fg,
    );
    draw_rtl(
        surface,
        font,
        PAGE_W - MARGIN_X - 8.0,
        ty,
        9.5,
        "التاريخ",
        header_fg,
    );
}

/// Renders an A4 Arabic RTL account statement PDF using embedded `XB-Riyaz.ttf`.
pub fn render_ledger_pdf(input: &LedgerPdfInput) -> Result<Vec<u8>, AppError> {
    let font = embedded_font()?;
    let mut document = Document::new();
    let settings = PageSettings::from_wh(PAGE_W, PAGE_H)
        .ok_or_else(|| AppError::Internal("Invalid A4 page settings".to_string()))?;

    let dark = rgb::Color::new(15, 23, 42); // #0f172a
    let muted = rgb::Color::new(71, 85, 105); // #475569
    let accent = rgb::Color::new(31, 78, 121); // #1f4e79
    let card_bg = rgb::Color::new(248, 250, 252); // #f8fafc
    let zebra_bg = rgb::Color::new(248, 250, 252); // #f8fafc
    let line_color = rgb::Color::new(203, 213, 225); // #cbd5e1
    let debit_color = rgb::Color::new(185, 28, 28);
    let credit_color = rgb::Color::new(22, 101, 52);

    let mut page = document.start_page_with(settings.clone());
    let mut surface = page.surface();

    // Header
    draw_rtl(
        &mut surface,
        &font,
        PAGE_W - MARGIN_X,
        52.0,
        18.0,
        &input.title,
        dark,
    );
    draw_rtl(
        &mut surface,
        &font,
        PAGE_W - MARGIN_X,
        72.0,
        11.0,
        &input.store_name,
        muted,
    );
    let party_line = format!("{}: {}", input.party_label, input.party_name);
    draw_rtl(
        &mut surface,
        &font,
        PAGE_W - MARGIN_X,
        90.0,
        10.5,
        &party_line,
        dark,
    );

    if let Some(phone) = input.party_phone.as_deref().filter(|s| !s.is_empty()) {
        draw_ltr(&mut surface, &font, MARGIN_X, 62.0, 9.5, phone, muted);
    }
    if let Some(addr) = input.party_address.as_deref().filter(|s| !s.is_empty()) {
        let short_addr = truncate_chars(addr, 45);
        draw_rtl(
            &mut surface,
            &font,
            PAGE_W - MARGIN_X,
            106.0,
            9.0,
            &short_addr,
            muted,
        );
    }
    draw_ltr(
        &mut surface,
        &font,
        MARGIN_X,
        78.0,
        8.5,
        &input.generated_at,
        muted,
    );
    fill_rect(&mut surface, MARGIN_X, 118.0, CONTENT_W, 2.0, accent);

    // 4 summary cards
    let card_gap = 8.0;
    let card_w = (CONTENT_W - card_gap * 3.0) / 4.0;
    let card_y = 132.0;
    let card_h = 46.0;
    let cards = [
        ("عدد الحركات", input.entries.len().to_string(), dark),
        (
            &input.balance_label,
            format!("{:.2}", input.final_balance),
            if input.final_balance > 0.0 {
                debit_color
            } else {
                credit_color
            },
        ),
        (
            "إجمالي الدائن",
            format!("{:.2}", input.total_credit),
            credit_color,
        ),
        (
            "إجمالي المدين",
            format!("{:.2}", input.total_debit),
            debit_color,
        ),
    ];

    for (idx, (label, value, val_color)) in cards.iter().enumerate() {
        let cx = MARGIN_X + idx as f32 * (card_w + card_gap);
        fill_rect(&mut surface, cx, card_y, card_w, card_h, card_bg);
        fill_rect(
            &mut surface,
            cx,
            card_y + card_h - 0.8,
            card_w,
            0.8,
            line_color,
        );
        draw_rtl(
            &mut surface,
            &font,
            cx + card_w - 8.0,
            card_y + 16.0,
            8.5,
            label,
            muted,
        );
        draw_ltr(
            &mut surface,
            &font,
            cx + 10.0,
            card_y + 35.0,
            11.0,
            value,
            *val_color,
        );
    }

    let mut y = card_y + card_h + 18.0;
    draw_table_header(&mut surface, &font, y);
    y += 24.0;

    if input.entries.is_empty() {
        draw_rtl(
            &mut surface,
            &font,
            PAGE_W / 2.0 + 40.0,
            y + 24.0,
            10.0,
            "لا توجد حركات مسجّلة في هذا الحساب",
            muted,
        );
    } else {
        for (idx, entry) in input.entries.iter().enumerate() {
            if y + 22.0 > BOTTOM_LIMIT {
                surface.finish();
                page.finish();
                page = document.start_page_with(settings.clone());
                surface = page.surface();
                y = 40.0;
                draw_table_header(&mut surface, &font, y);
                y += 24.0;
            }

            if idx % 2 == 1 {
                fill_rect(&mut surface, MARGIN_X, y, CONTENT_W, 20.0, zebra_bg);
            }
            fill_rect(&mut surface, MARGIN_X, y + 19.5, CONTENT_W, 0.5, line_color);

            let ty = y + 13.5;
            draw_ltr(
                &mut surface,
                &font,
                MARGIN_X + 6.0,
                ty,
                8.5,
                &format!("{:.2}", entry.balance),
                dark,
            );
            let credit_txt = if entry.credit > 0.0 {
                format!("{:.2}", entry.credit)
            } else {
                "—".to_string()
            };
            draw_ltr(
                &mut surface,
                &font,
                MARGIN_X + 94.0,
                ty,
                8.5,
                &credit_txt,
                credit_color,
            );
            let debit_txt = if entry.debit > 0.0 {
                format!("{:.2}", entry.debit)
            } else {
                "—".to_string()
            };
            draw_ltr(
                &mut surface,
                &font,
                MARGIN_X + 174.0,
                ty,
                8.5,
                &debit_txt,
                debit_color,
            );
            let desc = truncate_chars(&entry.description, 42);
            draw_rtl(&mut surface, &font, MARGIN_X + 412.0, ty, 8.5, &desc, dark);
            let short_date = truncate_chars(&entry.date, 16);
            draw_ltr(
                &mut surface,
                &font,
                PAGE_W - MARGIN_X - 88.0,
                ty,
                7.8,
                &short_date,
                muted,
            );

            y += 20.0;
        }
    }

    surface.finish();
    page.finish();

    document
        .finish()
        .map_err(|_| AppError::Internal("Failed to finalize PDF document".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_arabic_rtl_pdf() {
        let pdf = render_ledger_pdf(&LedgerPdfInput {
            store_name: "سوبر ماركت التجربة".to_string(),
            title: "كشف حساب عميل".to_string(),
            party_label: "العميل".to_string(),
            party_name: "أحمد محمد".to_string(),
            party_phone: Some("01000000001".to_string()),
            party_address: Some("القاهرة".to_string()),
            total_debit: 400.0,
            total_credit: 100.0,
            final_balance: 300.0,
            balance_label: "الرصيد المستحق".to_string(),
            generated_at: "2026-12-27 12:00".to_string(),
            entries: vec![
                LedgerPdfEntry {
                    date: "2026-12-27 10:00".to_string(),
                    description: "فاتورة بيع #1".to_string(),
                    debit: 400.0,
                    credit: 0.0,
                    balance: 400.0,
                },
                LedgerPdfEntry {
                    date: "2026-12-27 11:00".to_string(),
                    description: "سداد نقدي".to_string(),
                    debit: 0.0,
                    credit: 100.0,
                    balance: 300.0,
                },
            ],
        })
        .expect("pdf rendering succeeds");

        assert!(pdf.starts_with(b"%PDF-"));
        assert!(pdf.len() > 1024);
    }
}
