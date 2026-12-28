use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};

pub const MAX_BITMAP_WIDTH: u32 = 4096;
pub const MAX_BITMAP_HEIGHT: u32 = 16384;
pub const MAX_BITMAP_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PDF_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_PRINTER_NAME_LEN: usize = 256;

/// ESC/POS pulse command to kick open cash drawer pin 2 (standard RJ11).
pub const CASH_DRAWER_KICK_CMD: &[u8] = &[0x1B, 0x70, 0x00, 0x19, 0xFA];

/// ESC/POS initialize printer command.
const ESC_INIT: &[u8] = &[0x1B, 0x40];
/// ESC/POS feed 4 lines + partial cut.
const ESC_FEED_AND_CUT: &[u8] = &[0x1B, 0x64, 0x04, 0x1D, 0x56, 0x42, 0x03];
/// Maximum rows per `GS v 0` raster band so low-RAM thermal printers never overflow.
const ESC_POS_BAND_HEIGHT: u32 = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPrinterInfo {
    pub name: String,
    pub is_default: bool,
    pub status: String,
    pub driver_name: Option<String>,
    pub port_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrintBitmapRequest {
    pub printer_name: Option<String>,
    pub width: u32,
    pub height: u32,
    /// Supported formats: `"mono1"` (1-bit packed MSB-first, 1 = black) or `"rgba"`.
    pub format: String,
    pub pixels_base64: String,
    pub paper_width_mm: Option<u16>,
    /// Supported modes: `"auto"` (default, uses GDI), `"gdi"`, or `"escpos"`.
    pub mode: Option<String>,
    pub cut_paper: Option<bool>,
    pub open_drawer: Option<bool>,
    pub job_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrintPdfRequest {
    pub printer_name: Option<String>,
    pub pdf_base64: String,
    pub job_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintJobResult {
    pub ok: bool,
    pub printer: String,
    pub mode: String,
    pub bytes_written: usize,
    pub message: String,
}

pub fn validate_printer_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("يرجى اختيار طابعة أولاً".to_string());
    }
    if trimmed.chars().count() > MAX_PRINTER_NAME_LEN {
        return Err("اسم الطابعة طويل جداً".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("اسم الطابعة يحتوي على محارف غير صالحة".to_string());
    }
    Ok(trimmed.to_string())
}

fn sanitize_job_name(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or("POS Receipt")
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "POS Receipt".to_string()
    } else {
        trimmed.to_string()
    }
}

fn decode_base64_bounded(encoded: &str, max_bytes: usize, label: &str) -> Result<Vec<u8>, String> {
    let trimmed = encoded.trim();
    if trimmed.is_empty() {
        return Err(format!("بيانات {label} فارغة"));
    }
    // Strip optional data URI prefix safely.
    let payload = match trimmed.split_once(";base64,") {
        Some((_, rest)) => rest,
        None => trimmed,
    };
    let estimated = payload.len() / 4 * 3;
    if estimated > max_bytes + 3 {
        return Err(format!("حجم {label} يتجاوز الحد المسموح"));
    }
    let decoded = STANDARD
        .decode(payload)
        .map_err(|_| format!("تنسيق بيانات {label} غير صالح"))?;
    if decoded.len() > max_bytes {
        return Err(format!("حجم {label} يتجاوز الحد المسموح"));
    }
    Ok(decoded)
}

/// Converts packed 1-bit monochrome (`1 = black`, MSB-first) rows into `ESC/POS` `GS v 0` bytes.
pub fn encode_mono1_to_escpos_raster(
    width: u32,
    height: u32,
    mono1: &[u8],
    cut_paper: bool,
    open_drawer: bool,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || width > MAX_BITMAP_WIDTH || height > MAX_BITMAP_HEIGHT {
        return Err("أبعاد الصورة المرسلة للطباعة غير صالحة".to_string());
    }
    let row_bytes = width.div_ceil(8) as usize;
    let expected = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| "حجم الصورة غير صالح".to_string())?;
    if mono1.len() != expected {
        return Err("بيانات الصورة الأحادية لا تطابق الأبعاد المطلوبة".to_string());
    }

    let mut out = Vec::with_capacity(expected + 64);
    out.extend_from_slice(ESC_INIT);

    let x_l = (row_bytes & 0xFF) as u8;
    let x_h = ((row_bytes >> 8) & 0xFF) as u8;

    let mut y = 0u32;
    while y < height {
        let band_h = (height - y).min(ESC_POS_BAND_HEIGHT);
        let y_l = (band_h & 0xFF) as u8;
        let y_h = ((band_h >> 8) & 0xFF) as u8;
        // GS v 0 m xL xH yL yH
        out.extend_from_slice(&[0x1D, 0x76, 0x30, 0x00, x_l, x_h, y_l, y_h]);
        let start = (y as usize) * row_bytes;
        let end = start + (band_h as usize) * row_bytes;
        out.extend_from_slice(&mono1[start..end]);
        y += band_h;
    }

    if cut_paper {
        out.extend_from_slice(ESC_FEED_AND_CUT);
    } else {
        out.extend_from_slice(&[0x1B, 0x64, 0x03]);
    }
    if open_drawer {
        out.extend_from_slice(CASH_DRAWER_KICK_CMD);
    }
    Ok(out)
}

/// Converts RGBA pixels into packed 1-bit monochrome (`1 = black`, MSB-first).
pub fn rgba_to_mono1(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "أبعاد الصورة غير صالحة".to_string())?;
    if rgba.len() != expected {
        return Err("بيانات RGBA لا تطابق الأبعاد المطلوبة".to_string());
    }
    let row_bytes = width.div_ceil(8) as usize;
    let mut out = vec![0u8; row_bytes * (height as usize)];
    for y in 0..(height as usize) {
        for x in 0..(width as usize) {
            let idx = (y * (width as usize) + x) * 4;
            let a = rgba[idx + 3] as u32;
            if a < 64 {
                continue;
            }
            // Blend over white background before thresholding.
            let r = (rgba[idx] as u32 * a + 255 * (255 - a)) / 255;
            let g = (rgba[idx + 1] as u32 * a + 255 * (255 - a)) / 255;
            let b = (rgba[idx + 2] as u32 * a + 255 * (255 - a)) / 255;
            let luma = (299 * r + 587 * g + 114 * b) / 1000;
            if luma < 176 {
                out[y * row_bytes + (x / 8)] |= 0x80 >> (x % 8);
            }
        }
    }
    Ok(out)
}

/// Converts packed 1-bit monochrome (`1 = black`, MSB-first) into 32-bit BGRA pixels for GDI.
pub fn mono1_to_bgra(width: u32, height: u32, mono1: &[u8]) -> Result<Vec<u8>, String> {
    let row_bytes = width.div_ceil(8) as usize;
    let expected = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| "أبعاد الصورة غير صالحة".to_string())?;
    if mono1.len() != expected {
        return Err("بيانات الصورة الأحادية لا تطابق الأبعاد المطلوبة".to_string());
    }
    let mut bgra = vec![255u8; (width as usize) * (height as usize) * 4];
    for y in 0..(height as usize) {
        for x in 0..(width as usize) {
            let byte = mono1[y * row_bytes + (x / 8)];
            let is_black = (byte & (0x80 >> (x % 8))) != 0;
            if is_black {
                let idx = (y * (width as usize) + x) * 4;
                bgra[idx] = 0;
                bgra[idx + 1] = 0;
                bgra[idx + 2] = 0;
                bgra[idx + 3] = 255;
            }
        }
    }
    Ok(bgra)
}

/// Converts RGBA pixels into 32-bit BGRA pixels composited over a white background.
pub fn rgba_to_bgra(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "أبعاد الصورة غير صالحة".to_string())?;
    if rgba.len() != expected {
        return Err("بيانات RGBA لا تطابق الأبعاد المطلوبة".to_string());
    }
    let mut bgra = vec![255u8; expected];
    for chunk in (0..expected).step_by(4) {
        let a = rgba[chunk + 3] as u32;
        let r = (rgba[chunk] as u32 * a + 255 * (255 - a)) / 255;
        let g = (rgba[chunk + 1] as u32 * a + 255 * (255 - a)) / 255;
        let b = (rgba[chunk + 2] as u32 * a + 255 * (255 - a)) / 255;
        bgra[chunk] = b as u8;
        bgra[chunk + 1] = g as u8;
        bgra[chunk + 2] = r as u8;
        bgra[chunk + 3] = 255;
    }
    Ok(bgra)
}

/// Generates a clean monochrome 80mm diagnostic calibration slip purely in Rust.
pub fn build_test_receipt_mono1() -> (u32, u32, Vec<u8>) {
    let width: u32 = 576;
    let height: u32 = 240;
    let row_bytes = width.div_ceil(8) as usize;
    let mut data = vec![0u8; row_bytes * (height as usize)];

    let set_px = |buf: &mut [u8], x: u32, y: u32| {
        if x < width && y < height {
            buf[(y as usize) * row_bytes + (x as usize / 8)] |= 0x80 >> (x % 8);
        }
    };

    // Outer double border
    for x in 12..(width - 12) {
        for t in 0..4 {
            set_px(&mut data, x, 12 + t);
            set_px(&mut data, x, height - 16 + t);
        }
    }
    for y in 12..(height - 12) {
        for t in 0..4 {
            set_px(&mut data, 12 + t, y);
            set_px(&mut data, width - 16 + t, y);
        }
    }

    // Horizontal rule bands
    for x in 36..(width - 36) {
        for t in 0..3 {
            set_px(&mut data, x, 60 + t);
            set_px(&mut data, x, 180 + t);
        }
    }

    // Checkerboard calibration strip (tests dot alignment & crispness)
    for y in 84..156 {
        for x in 48..(width - 48) {
            if (((x - 48) / 24) + ((y - 84) / 24)) % 2 == 0 {
                set_px(&mut data, x, y);
            }
        }
    }

    (width, height, data)
}

fn validate_bitmap_request(req: &PrintBitmapRequest) -> Result<(String, Vec<u8>, String), String> {
    if req.width == 0 || req.height == 0 {
        return Err("أبعاد الصورة يجب أن تكون أكبر من صفر".to_string());
    }
    if req.width > MAX_BITMAP_WIDTH || req.height > MAX_BITMAP_HEIGHT {
        return Err("أبعاد الصورة تتجاوز الحد المسموح للطباعة".to_string());
    }
    let format = req.format.trim().to_ascii_lowercase();
    if format != "mono1" && format != "rgba" {
        return Err("تنسيق الصورة غير مدعوم (المتاح: mono1 أو rgba)".to_string());
    }
    let pixels = decode_base64_bounded(&req.pixels_base64, MAX_BITMAP_BYTES, "الصورة")?;
    let expected = if format == "mono1" {
        (req.width.div_ceil(8) as usize).checked_mul(req.height as usize)
    } else {
        (req.width as usize)
            .checked_mul(req.height as usize)
            .and_then(|n| n.checked_mul(4))
    };
    if expected != Some(pixels.len()) {
        return Err("حجم بيانات الصورة لا يطابق الأبعاد المطلوبة".to_string());
    }
    let mode = req
        .mode
        .as_deref()
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    if !matches!(mode.as_str(), "auto" | "gdi" | "escpos") {
        return Err("وضع الطباعة غير صالح (auto أو gdi أو escpos)".to_string());
    }
    Ok((format, pixels, mode))
}

fn resolve_target_printer(requested: Option<&str>) -> Result<String, String> {
    if let Some(name) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        return validate_printer_name(name);
    }
    let printers = list_printers()?;
    if let Some(def) = printers.iter().find(|p| p.is_default) {
        return Ok(def.name.clone());
    }
    printers
        .first()
        .map(|p| p.name.clone())
        .ok_or_else(|| "لا توجد طابعات مثبتة على هذا الجهاز".to_string())
}

/// Lists available printers installed on this computer.
pub fn list_printers() -> Result<Vec<SystemPrinterInfo>, String> {
    #[cfg(target_os = "windows")]
    {
        win32::list_printers()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(non_windows::list_printers())
    }
}

/// Prints a monochrome or RGBA raster image using the native OS print engine.
pub fn print_bitmap(req: &PrintBitmapRequest) -> Result<PrintJobResult, String> {
    let (format, pixels, mode) = validate_bitmap_request(req)?;
    let printer = resolve_target_printer(req.printer_name.as_deref())?;
    let job_name = sanitize_job_name(req.job_name.as_deref());
    let cut_paper = req.cut_paper.unwrap_or(true);
    let open_drawer = req.open_drawer.unwrap_or(false);
    let effective_mode = if mode == "auto" { "gdi" } else { mode.as_str() };

    if effective_mode == "escpos" {
        let mono1 = if format == "mono1" {
            pixels
        } else {
            rgba_to_mono1(req.width, req.height, &pixels)?
        };
        let escpos =
            encode_mono1_to_escpos_raster(req.width, req.height, &mono1, cut_paper, open_drawer)?;
        let written = dispatch_raw(&printer, &job_name, &escpos)?;
        return Ok(PrintJobResult {
            ok: true,
            printer,
            mode: "escpos".to_string(),
            bytes_written: written,
            message: "تم إرسال الفاتورة إلى الطابعة الحرارية بنجاح".to_string(),
        });
    }

    let bgra = if format == "mono1" {
        mono1_to_bgra(req.width, req.height, &pixels)?
    } else {
        rgba_to_bgra(req.width, req.height, &pixels)?
    };
    let written = dispatch_gdi(&printer, &job_name, req.width, req.height, &bgra)?;
    if open_drawer {
        let _ = dispatch_raw(&printer, "Cash Drawer", CASH_DRAWER_KICK_CMD);
    }
    Ok(PrintJobResult {
        ok: true,
        printer,
        mode: "gdi".to_string(),
        bytes_written: written,
        message: "تم إرسال المستند للطباعة بنجاح".to_string(),
    })
}

/// Prints a base64-encoded PDF document on the selected or default printer.
pub fn print_pdf(req: &PrintPdfRequest, temp_dir: &Path) -> Result<PrintJobResult, String> {
    let pdf_bytes = decode_base64_bounded(&req.pdf_base64, MAX_PDF_BYTES, "ملف PDF")?;
    if !pdf_bytes.starts_with(b"%PDF-") {
        return Err("الملف المرسل ليس مستند PDF صالحاً".to_string());
    }
    let printer = resolve_target_printer(req.printer_name.as_deref())?;
    let job_name = sanitize_job_name(req.job_name.as_deref());
    let written = dispatch_pdf(&printer, temp_dir, &job_name, &pdf_bytes)?;
    Ok(PrintJobResult {
        ok: true,
        printer,
        mode: "pdf".to_string(),
        bytes_written: written,
        message: "تم إرسال ملف PDF للطباعة بنجاح".to_string(),
    })
}

/// Sends a standard RJ11 cash drawer kick pulse to the printer.
pub fn open_cash_drawer(printer_name: Option<&str>) -> Result<PrintJobResult, String> {
    let printer = resolve_target_printer(printer_name)?;
    let written = dispatch_raw(&printer, "Cash Drawer", CASH_DRAWER_KICK_CMD)?;
    Ok(PrintJobResult {
        ok: true,
        printer,
        mode: "raw".to_string(),
        bytes_written: written,
        message: "تم إرسال أمر فتح درج النقدية بنجاح".to_string(),
    })
}

/// Prints a crisp diagnostic test page to verify printer alignment and connectivity.
pub fn print_test_page(
    printer_name: Option<&str>,
    mode: Option<&str>,
) -> Result<PrintJobResult, String> {
    let (width, height, mono1) = build_test_receipt_mono1();
    let req = PrintBitmapRequest {
        printer_name: printer_name.map(str::to_string),
        width,
        height,
        format: "mono1".to_string(),
        pixels_base64: STANDARD.encode(&mono1),
        paper_width_mm: Some(80),
        mode: mode.map(str::to_string),
        cut_paper: Some(true),
        open_drawer: Some(false),
        job_name: Some("POS Printer Test".to_string()),
    };
    print_bitmap(&req)
}

fn dispatch_raw(printer: &str, job_name: &str, data: &[u8]) -> Result<usize, String> {
    #[cfg(target_os = "windows")]
    {
        win32::print_raw_bytes(printer, job_name, data)
    }
    #[cfg(not(target_os = "windows"))]
    {
        non_windows::dispatch(printer, job_name, data.len())
    }
}

fn dispatch_gdi(
    printer: &str,
    job_name: &str,
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<usize, String> {
    #[cfg(target_os = "windows")]
    {
        win32::print_gdi_bitmap(printer, job_name, width, height, bgra)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (width, height);
        non_windows::dispatch(printer, job_name, bgra.len())
    }
}

fn dispatch_pdf(
    printer: &str,
    temp_dir: &Path,
    job_name: &str,
    pdf_bytes: &[u8],
) -> Result<usize, String> {
    #[cfg(target_os = "windows")]
    {
        win32::print_pdf_bytes(printer, temp_dir, job_name, pdf_bytes)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = temp_dir;
        non_windows::dispatch(printer, job_name, pdf_bytes.len())
    }
}

#[cfg(not(target_os = "windows"))]
mod non_windows {
    use super::SystemPrinterInfo;

    pub fn list_printers() -> Vec<SystemPrinterInfo> {
        let Ok(raw) = std::env::var("POS_TEST_PRINTERS") else {
            return Vec::new();
        };
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .enumerate()
            .map(|(i, name)| SystemPrinterInfo {
                name: name.to_string(),
                is_default: i == 0,
                status: "ready".to_string(),
                driver_name: Some("POS Virtual Printer".to_string()),
                port_name: Some("TEST:".to_string()),
            })
            .collect()
    }

    pub fn dispatch(printer: &str, _job_name: &str, len: usize) -> Result<usize, String> {
        let available = list_printers();
        if available.iter().any(|p| p.name == printer) {
            return Ok(len);
        }
        Err("محرك الطباعة المباشر متاح على نظام Windows".to_string())
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    use std::ffi::c_void;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;
    use std::time::{Duration, SystemTime};

    use pos_db::generate_random_hex;

    use super::SystemPrinterInfo;

    const PRINTER_ENUM_LOCAL: u32 = 0x0000_0002;
    const PRINTER_ENUM_CONNECTIONS: u32 = 0x0000_0004;
    const PRINTER_STATUS_ERROR: u32 = 0x0000_0002;
    const PRINTER_STATUS_OFFLINE: u32 = 0x0000_0080;
    const PRINTER_STATUS_PAUSED: u32 = 0x0000_0001;
    const PRINTER_STATUS_PAPER_OUT: u32 = 0x0000_0010;
    const HORZRES: i32 = 8;
    const VERTRES: i32 = 10;
    const HALFTONE: i32 = 4;
    const DIB_RGB_COLORS: u32 = 0;
    const SRCCOPY: u32 = 0x00CC_0020;
    const BI_RGB: u32 = 0;
    const SW_HIDE: i32 = 0;

    #[repr(C)]
    struct PrinterInfo2W {
        p_server_name: *mut u16,
        p_printer_name: *mut u16,
        p_share_name: *mut u16,
        p_port_name: *mut u16,
        p_driver_name: *mut u16,
        p_comment: *mut u16,
        p_location: *mut u16,
        p_dev_mode: *mut c_void,
        p_sep_file: *mut u16,
        p_print_processor: *mut u16,
        p_datatype: *mut u16,
        p_parameters: *mut u16,
        p_security_descriptor: *mut c_void,
        attributes: u32,
        priority: u32,
        default_priority: u32,
        start_time: u32,
        until_time: u32,
        status: u32,
        c_jobs: u32,
        average_ppm: u32,
    }

    #[repr(C)]
    struct DocInfo1W {
        p_doc_name: *mut u16,
        p_output_file: *mut u16,
        p_datatype: *mut u16,
    }

    #[repr(C)]
    struct DocInfoW {
        cb_size: i32,
        lpsz_doc_name: *const u16,
        lpsz_output: *const u16,
        lpsz_datatype: *const u16,
        fw_type: u32,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "winspool")]
    extern "system" {
        fn EnumPrintersW(
            flags: u32,
            name: *const u16,
            level: u32,
            p_printer_enum: *mut u8,
            cb_buf: u32,
            pcb_needed: *mut u32,
            pc_returned: *mut u32,
        ) -> i32;
        fn GetDefaultPrinterW(psz_buffer: *mut u16, pcch_buffer: *mut u32) -> i32;
        fn OpenPrinterW(
            p_printer_name: *const u16,
            ph_printer: *mut *mut c_void,
            p_default: *const c_void,
        ) -> i32;
        fn ClosePrinter(h_printer: *mut c_void) -> i32;
        fn StartDocPrinterW(
            h_printer: *mut c_void,
            level: u32,
            p_doc_info: *const DocInfo1W,
        ) -> u32;
        fn EndDocPrinter(h_printer: *mut c_void) -> i32;
        fn StartPagePrinter(h_printer: *mut c_void) -> i32;
        fn EndPagePrinter(h_printer: *mut c_void) -> i32;
        fn WritePrinter(
            h_printer: *mut c_void,
            p_buf: *const c_void,
            cb_buf: u32,
            pc_written: *mut u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateDCW(
            pwsz_driver: *const u16,
            pwsz_device: *const u16,
            psz_port: *const u16,
            pdm: *const c_void,
        ) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn GetDeviceCaps(hdc: *mut c_void, index: i32) -> i32;
        fn StartDocW(hdc: *mut c_void, lpdi: *const DocInfoW) -> i32;
        fn EndDoc(hdc: *mut c_void) -> i32;
        fn StartPage(hdc: *mut c_void) -> i32;
        fn EndPage(hdc: *mut c_void) -> i32;
        fn SetStretchBltMode(hdc: *mut c_void, mode: i32) -> i32;
        fn StretchDIBits(
            hdc: *mut c_void,
            x_dest: i32,
            y_dest: i32,
            dest_width: i32,
            dest_height: i32,
            x_src: i32,
            y_src: i32,
            src_width: i32,
            src_height: i32,
            lp_bits: *const c_void,
            lpbmi: *const BitmapInfo,
            i_usage: u32,
            rop: u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    unsafe fn from_wide_ptr(ptr: *const u16) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 && len < 1024 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    fn get_default_printer_name() -> Option<String> {
        let mut needed: u32 = 0;
        unsafe {
            let _ = GetDefaultPrinterW(ptr::null_mut(), &mut needed);
            if needed == 0 || needed > 2048 {
                return None;
            }
            let mut buf = vec![0u16; needed as usize];
            if GetDefaultPrinterW(buf.as_mut_ptr(), &mut needed) == 0 {
                return None;
            }
            from_wide_ptr(buf.as_ptr())
        }
    }

    fn map_printer_status(status: u32) -> &'static str {
        if (status & PRINTER_STATUS_OFFLINE) != 0 {
            "offline"
        } else if (status & PRINTER_STATUS_PAPER_OUT) != 0 {
            "paper_out"
        } else if (status & PRINTER_STATUS_ERROR) != 0 {
            "error"
        } else if (status & PRINTER_STATUS_PAUSED) != 0 {
            "paused"
        } else {
            "ready"
        }
    }

    pub fn list_printers() -> Result<Vec<SystemPrinterInfo>, String> {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let mut needed: u32 = 0;
        let mut returned: u32 = 0;
        unsafe {
            let _ = EnumPrintersW(
                flags,
                ptr::null(),
                2,
                ptr::null_mut(),
                0,
                &mut needed,
                &mut returned,
            );
            if needed == 0 {
                return Ok(Vec::new());
            }
            let mut buf = vec![0u8; needed as usize];
            if EnumPrintersW(
                flags,
                ptr::null(),
                2,
                buf.as_mut_ptr(),
                needed,
                &mut needed,
                &mut returned,
            ) == 0
            {
                return Err("تعذر قراءة قائمة الطابعات المثبتة على النظام".to_string());
            }

            let default_name = get_default_printer_name();
            let infos =
                std::slice::from_raw_parts(buf.as_ptr() as *const PrinterInfo2W, returned as usize);
            let mut result = Vec::with_capacity(infos.len());
            for info in infos {
                let Some(name) = from_wide_ptr(info.p_printer_name) else {
                    continue;
                };
                let is_default = default_name
                    .as_deref()
                    .is_some_and(|def| def.eq_ignore_ascii_case(&name));
                result.push(SystemPrinterInfo {
                    name,
                    is_default,
                    status: map_printer_status(info.status).to_string(),
                    driver_name: from_wide_ptr(info.p_driver_name),
                    port_name: from_wide_ptr(info.p_port_name),
                });
            }
            result.sort_by(|a, b| {
                b.is_default
                    .cmp(&a.is_default)
                    .then_with(|| a.name.cmp(&b.name))
            });
            Ok(result)
        }
    }

    pub fn print_raw_bytes(printer: &str, job_name: &str, data: &[u8]) -> Result<usize, String> {
        let printer_w = to_wide(printer);
        let mut doc_name_w = to_wide(job_name);
        let mut datatype_w = to_wide("RAW");
        let mut handle: *mut c_void = ptr::null_mut();

        unsafe {
            if OpenPrinterW(printer_w.as_ptr(), &mut handle, ptr::null()) == 0 || handle.is_null() {
                return Err(format!("تعذر فتح الطابعة: {printer}"));
            }
            let doc_info = DocInfo1W {
                p_doc_name: doc_name_w.as_mut_ptr(),
                p_output_file: ptr::null_mut(),
                p_datatype: datatype_w.as_mut_ptr(),
            };
            let job_id = StartDocPrinterW(handle, 1, &doc_info);
            if job_id == 0 {
                let _ = ClosePrinter(handle);
                return Err("تعذر بدء مهمة الطباعة الخام".to_string());
            }
            if StartPagePrinter(handle) == 0 {
                let _ = EndDocPrinter(handle);
                let _ = ClosePrinter(handle);
                return Err("تعذر بدء صفحة الطباعة".to_string());
            }
            let mut total_written = 0usize;
            for chunk in data.chunks(65_536) {
                let mut written: u32 = 0;
                let ok = WritePrinter(
                    handle,
                    chunk.as_ptr() as *const c_void,
                    chunk.len() as u32,
                    &mut written,
                );
                if ok == 0 {
                    let _ = EndPagePrinter(handle);
                    let _ = EndDocPrinter(handle);
                    let _ = ClosePrinter(handle);
                    return Err("تعذر إرسال البيانات إلى الطابعة".to_string());
                }
                total_written += written as usize;
            }
            let _ = EndPagePrinter(handle);
            let _ = EndDocPrinter(handle);
            let _ = ClosePrinter(handle);
            Ok(total_written)
        }
    }

    pub fn print_gdi_bitmap(
        printer: &str,
        job_name: &str,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> Result<usize, String> {
        let driver_w = to_wide("WINSPOOL");
        let printer_w = to_wide(printer);
        let job_w = to_wide(job_name);

        unsafe {
            let hdc = CreateDCW(
                driver_w.as_ptr(),
                printer_w.as_ptr(),
                ptr::null(),
                ptr::null(),
            );
            if hdc.is_null() {
                return Err(format!("تعذر الاتصال بتعريف الطابعة: {printer}"));
            }

            let page_w = GetDeviceCaps(hdc, HORZRES);
            let page_h = GetDeviceCaps(hdc, VERTRES);
            if page_w <= 0 || page_h <= 0 {
                let _ = DeleteDC(hdc);
                return Err("تعذر قراءة أبعاد ورقة الطابعة".to_string());
            }

            let doc_info = DocInfoW {
                cb_size: std::mem::size_of::<DocInfoW>() as i32,
                lpsz_doc_name: job_w.as_ptr(),
                lpsz_output: ptr::null(),
                lpsz_datatype: ptr::null(),
                fw_type: 0,
            };
            if StartDocW(hdc, &doc_info) <= 0 {
                let _ = DeleteDC(hdc);
                return Err("تعذر بدء مستند الطباعة".to_string());
            }

            let _ = SetStretchBltMode(hdc, HALFTONE);
            let scale = (page_w as f64) / (width as f64);
            let src_rows_per_page = ((page_h as f64) / scale).floor().max(1.0) as u32;
            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: width as i32,
                    bi_height: -(height as i32), // top-down DIB
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: bgra.len() as u32,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };

            let mut src_y = 0u32;
            while src_y < height {
                let slice_h = (height - src_y).min(src_rows_per_page);
                let dest_h = ((slice_h as f64) * scale).round().max(1.0) as i32;
                if StartPage(hdc) <= 0 {
                    let _ = EndDoc(hdc);
                    let _ = DeleteDC(hdc);
                    return Err("تعذر تجهيز صفحة الطباعة".to_string());
                }
                let drawn = StretchDIBits(
                    hdc,
                    0,
                    0,
                    page_w,
                    dest_h.min(page_h),
                    0,
                    src_y as i32,
                    width as i32,
                    slice_h as i32,
                    bgra.as_ptr() as *const c_void,
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                let _ = EndPage(hdc);
                if drawn <= 0 {
                    let _ = EndDoc(hdc);
                    let _ = DeleteDC(hdc);
                    return Err("تعذر رسم الفاتورة على صفحة الطباعة".to_string());
                }
                src_y += slice_h;
            }

            let _ = EndDoc(hdc);
            let _ = DeleteDC(hdc);
            Ok(bgra.len())
        }
    }

    pub fn print_pdf_bytes(
        printer: &str,
        temp_dir: &Path,
        _job_name: &str,
        pdf_bytes: &[u8],
    ) -> Result<usize, String> {
        let print_dir = temp_dir.join("print-jobs");
        fs::create_dir_all(&print_dir)
            .map_err(|err| format!("تعذر إنشاء مجلد الطباعة المؤقت: {err}"))?;

        // Clean up old print temp files older than 5 minutes.
        if let Ok(entries) = fs::read_dir(&print_dir) {
            let cutoff = SystemTime::now()
                .checked_sub(Duration::from_secs(300))
                .unwrap_or(SystemTime::UNIX_EPOCH);
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(modified) = meta.modified() {
                        if modified < cutoff {
                            let _ = fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }

        let pdf_path = print_dir.join(format!("pos-job-{}.pdf", generate_random_hex(6)));
        fs::write(&pdf_path, pdf_bytes)
            .map_err(|err| format!("تعذر حفظ ملف PDF المؤقت للطباعة: {err}"))?;

        let verb_w = to_wide("printto");
        let file_w = to_wide(&pdf_path.to_string_lossy());
        let param_w = to_wide(&format!("\"{printer}\""));
        let res = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                verb_w.as_ptr(),
                file_w.as_ptr(),
                param_w.as_ptr(),
                ptr::null(),
                SW_HIDE,
            )
        };
        if res <= 32 {
            let _ = fs::remove_file(&pdf_path);
            return Err(
                "تعذر إرسال ملف PDF إلى الطابعة تلقائياً؛ تأكد من وجود عارض PDF على الجهاز أو استخدم الطباعة المباشرة"
                    .to_string(),
            );
        }
        Ok(pdf_bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_printer_names_strictly() {
        assert!(validate_printer_name("").is_err());
        assert!(validate_printer_name("Bad\0Name").is_err());
        assert!(validate_printer_name("Bad\nName").is_err());
        assert!(validate_printer_name(&"a".repeat(300)).is_err());
        assert_eq!(
            validate_printer_name("  XP-80C  ").expect("valid printer"),
            "XP-80C"
        );
    }

    #[test]
    fn encodes_mono1_into_escpos_raster_bands_and_drawer_kick() {
        let width = 16u32;
        let height = 300u32; // forces 2 bands: 256 + 44 rows
        let mono1 = vec![0xAAu8; 2 * (height as usize)];
        let encoded = encode_mono1_to_escpos_raster(width, height, &mono1, true, true)
            .expect("escpos encode");
        assert!(encoded.starts_with(ESC_INIT));
        // First band header: GS v 0 0 2 0 0 1 (256 rows)
        assert_eq!(&encoded[2..10], &[0x1D, 0x76, 0x30, 0x00, 2, 0, 0x00, 0x01]);
        let second_header_offset = 10 + (2 * 256);
        assert_eq!(
            &encoded[second_header_offset..second_header_offset + 8],
            &[0x1D, 0x76, 0x30, 0x00, 2, 0, 44, 0]
        );
        assert!(encoded.ends_with(CASH_DRAWER_KICK_CMD));
    }

    #[test]
    fn converts_rgba_to_mono1_and_bgra_accurately() {
        // 2 pixels: pure black, pure white
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255];
        let mono = rgba_to_mono1(2, 1, &rgba).expect("rgba to mono1");
        assert_eq!(mono, vec![0x80]);

        let bgra = mono1_to_bgra(2, 1, &mono).expect("mono1 to bgra");
        assert_eq!(&bgra[0..4], &[0, 0, 0, 255]);
        assert_eq!(&bgra[4..8], &[255, 255, 255, 255]);
    }

    #[test]
    fn builds_valid_test_receipt_bitmap() {
        let (w, h, data) = build_test_receipt_mono1();
        assert_eq!(w, 576);
        assert_eq!(h, 240);
        assert_eq!(data.len(), (w.div_ceil(8) * h) as usize);
        assert!(data.iter().any(|&b| b != 0));
    }

    #[test]
    fn rejects_invalid_pdf_and_oversized_bitmap() {
        let bad_pdf = PrintPdfRequest {
            printer_name: Some("XP-80C".to_string()),
            pdf_base64: STANDARD.encode(b"NOT_A_PDF"),
            job_name: None,
        };
        assert!(print_pdf(&bad_pdf, Path::new(".")).is_err());

        let bad_bmp = PrintBitmapRequest {
            printer_name: Some("XP-80C".to_string()),
            width: 5000,
            height: 10,
            format: "mono1".to_string(),
            pixels_base64: STANDARD.encode([0u8; 10]),
            paper_width_mm: Some(80),
            mode: Some("auto".to_string()),
            cut_paper: Some(true),
            open_drawer: Some(false),
            job_name: None,
        };
        assert!(print_bitmap(&bad_bmp).is_err());
    }
}
