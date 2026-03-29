#![windows_subsystem = "windows"]

use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::Mutex;
use std::fs;
use std::path::PathBuf;
use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ===== グローバルカウンター =====
static KEY_TOTAL:   AtomicI64 = AtomicI64::new(0);
static KEY_SESSION: AtomicI64 = AtomicI64::new(0);
static CLK_TOTAL:   AtomicI64 = AtomicI64::new(0);
static CLK_SESSION: AtomicI64 = AtomicI64::new(0);
static SCR_TOTAL:   AtomicI64 = AtomicI64::new(0);
static SCR_SESSION: AtomicI64 = AtomicI64::new(0);
static CURRENT_DPI: AtomicU32 = AtomicU32::new(96);

// Window style 定数
const WS_POPUP_STYLE:      u32 = 0x80000000;
const WS_CHILD_STYLE:      u32 = 0x40000000;
const WS_CLIPSIBLINGS_STY: u32 = 0x04000000;
const EVENT_OBJ_LOCCHANGE: u32 = 0x800B;
const WINEVENT_OUTOFCTX:   u32 = 0x0000;

const WIDGET_HEIGHT: i32 = 30;
const WIDGET_WIDTH:  i32 = 240;

// タスクバーと馴染む背景色
const BG_R: u8 = 32;
const BG_G: u8 = 32;
const BG_B: u8 = 32;

// ポップアップ背景
const POP_R: u8 = 24;
const POP_G: u8 = 24;
const POP_B: u8 = 24;

// メニュー ID
const IDM_RESET:    usize = 101;
const IDM_STARTUP:  usize = 102;
const IDM_RESETPOS: usize = 103;
const IDM_EXIT:     usize = 104;

// スタートアップ レジストリ
const REG_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const REG_KEY:  &str = "KeyCounter";

// ===== アプリ状態 =====
struct State {
    hwnd:         isize,
    taskbar_hwnd: Option<HWND>,
    tray_hwnd:    Option<HWND>,
    hook:         Option<HWINEVENTHOOK>,
    embedded:     bool,
    dragging:     bool,
    drag_mouse_x: i32,
    drag_offset:  i32,
    tray_offset:  i32,
}
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
fn lock() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

static mut KB_HOOK: HHOOK = HHOOK(std::ptr::null_mut());
static mut MS_HOOK: HHOOK = HHOOK(std::ptr::null_mut());
static mut POPUP:   HWND  = HWND(std::ptr::null_mut());

// ===== データ保存 =====
static RESET_DATE: Mutex<String> = Mutex::new(String::new());

fn data_path() -> PathBuf {
    let a = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(a).join("keycounter.dat")
}

fn load_data() {
    if let Ok(s) = fs::read_to_string(data_path()) {
        let parts: Vec<&str> = s.splitn(4, ',').collect();
        if parts.len() >= 3 {
            if let (Ok(k), Ok(c), Ok(sc)) = (
                parts[0].trim().parse::<i64>(),
                parts[1].trim().parse::<i64>(),
                parts[2].trim().parse::<i64>(),
            ) {
                KEY_TOTAL.store(k, Ordering::Relaxed);
                CLK_TOTAL.store(c, Ordering::Relaxed);
                SCR_TOTAL.store(sc, Ordering::Relaxed);
            }
        }
        if parts.len() >= 4 {
            let mut rd = RESET_DATE.lock().unwrap_or_else(|e| e.into_inner());
            *rd = parts[3].trim().to_string();
        }
    }
}

fn save_data() {
    let rd = RESET_DATE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let _ = fs::write(data_path(), format!("{},{},{},{}",
        KEY_TOTAL.load(Ordering::Relaxed),
        CLK_TOTAL.load(Ordering::Relaxed),
        SCR_TOTAL.load(Ordering::Relaxed),
        rd));
}

fn set_reset_date_now() {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs()).unwrap_or(0);
    let date = unix_to_local(secs);
    let mut rd = RESET_DATE.lock().unwrap_or_else(|e| e.into_inner());
    *rd = date;
}

fn unix_to_local(secs: u64) -> String {
    unsafe {
        use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        let ft_val: u64 = (secs + 11644473600) * 10_000_000;
        let ft = FILETIME {
            dwLowDateTime:  (ft_val & 0xFFFF_FFFF) as u32,
            dwHighDateTime: (ft_val >> 32) as u32,
        };
        let mut utc   = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
        {
            return format!("{:04}/{:02}/{:02}  {:02}:{:02}",
                local.wYear, local.wMonth, local.wDay,
                local.wHour, local.wMinute);
        }
    }
    "不明".to_string()
}

// ===== スタートアップ =====
fn is_startup_enabled() -> bool {
    unsafe {
        let path = wstr(REG_PATH);
        let key  = wstr(REG_KEY);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER,
            PCWSTR::from_raw(path.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut sz: u32 = 0;
        let ok = RegQueryValueExW(hkey, PCWSTR::from_raw(key.as_ptr()),
            None, None, None, Some(&mut sz)).is_ok() && sz > 0;
        let _ = RegCloseKey(hkey);
        ok
    }
}

fn set_startup(enable: bool) {
    unsafe {
        let path = wstr(REG_PATH);
        let key  = wstr(REG_KEY);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER,
            PCWSTR::from_raw(path.as_ptr()), 0, KEY_SET_VALUE, &mut hkey).is_err() {
            return;
        }
        if enable {
            let mut buf = [0u16; 260];
            let len = GetModuleFileNameW(None, &mut buf) as usize;
            if len > 0 {
                let data = &buf[..len + 1];
                let bytes = std::slice::from_raw_parts(
                    data.as_ptr() as *const u8, data.len() * 2);
                let _ = RegSetValueExW(hkey, PCWSTR::from_raw(key.as_ptr()),
                    0, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR::from_raw(key.as_ptr()));
        }
        let _ = RegCloseKey(hkey);
    }
}

// ===== ユーティリティ =====
fn wstr(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 数値フォーマット: 7桁以上で K/M/G/T 変換
fn fmt_n(n: i64) -> String {
    let thresholds: &[(i64, &str)] = &[
        (1_000_000_000_000, "T"),
        (1_000_000_000,     "G"),
        (1_000_000,         "M"),
        (1_000,             "K"),
    ];
    let plain = n.to_string();
    if plain.len() <= 6 {
        let mut r = String::new();
        for (i, c) in plain.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 { r.push(','); }
            r.push(c);
        }
        return r.chars().rev().collect();
    }
    for &(div, suffix) in thresholds {
        if n >= div {
            let whole = n / div;
            let frac  = (n % div) * 10 / div;
            return if frac == 0 {
                format!("{}{}", whole, suffix)
            } else {
                format!("{}.{}{}", whole, frac, suffix)
            };
        }
    }
    plain
}

fn sc(px: i32) -> i32 {
    let dpi = CURRENT_DPI.load(Ordering::Relaxed);
    (px as f64 * dpi as f64 / 96.0).round() as i32
}

fn refresh_dpi(hwnd: HWND) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 { CURRENT_DPI.store(dpi, Ordering::Relaxed); }
    }
}

fn cr(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

// ===== GDI ヘルパー =====
unsafe fn font(size: i32, bold: bool) -> HFONT {
    CreateFontW(
        sc(size), 0, 0, 0,
        if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
        0, 0, 0,
        DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32, CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
        PCWSTR::from_raw(wstr("Segoe UI").as_ptr()),
    )
}

unsafe fn txt(dc: HDC, s: &str, x: i32, y: i32, c: COLORREF, f: HFONT) {
    let old = SelectObject(dc, f);
    SetTextColor(dc, c);
    SetBkMode(dc, TRANSPARENT);
    let ws = wstr(s);
    let _ = TextOutW(dc, x, y, &ws[..ws.len()-1]);
    SelectObject(dc, old);
}

unsafe fn txt_right(dc: HDC, s: &str, right: i32, y: i32, c: COLORREF, f: HFONT) {
    let old = SelectObject(dc, f);
    SetTextColor(dc, c);
    SetBkMode(dc, TRANSPARENT);
    let ws = wstr(s);
    let n  = (ws.len() - 1) as i32;
    let mut sz = SIZE::default();
    GetTextExtentPoint32W(dc, &ws[..ws.len()-1], &mut sz);
    let _ = TextOutW(dc, right - sz.cx, y, &ws[..n as usize]);
    SelectObject(dc, old);
}

unsafe fn fill(dc: HDC, r: &RECT, c: COLORREF) {
    let b = CreateSolidBrush(c);
    FillRect(dc, r, b);
    let _ = DeleteObject(b);
}

unsafe fn hline(dc: HDC, x1: i32, x2: i32, y: i32, c: COLORREF) {
    let r = RECT { left: x1, top: y, right: x2, bottom: y + 1 };
    fill(dc, &r, c);
}

unsafe fn vline(dc: HDC, x: i32, y1: i32, y2: i32, c: COLORREF) {
    let r = RECT { left: x, top: y1, right: x + 1, bottom: y2 };
    fill(dc, &r, c);
}

// ===== グローバルフック =====
unsafe extern "system" fn kb_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && (wp.0 == WM_KEYDOWN as usize || wp.0 == WM_SYSKEYDOWN as usize)
    {
        KEY_TOTAL.fetch_add(1, Ordering::Relaxed);
        KEY_SESSION.fetch_add(1, Ordering::Relaxed);
    }
    CallNextHookEx(KB_HOOK, code, wp, lp)
}

unsafe extern "system" fn ms_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        match wp.0 as u32 {
            v if v == WM_LBUTTONDOWN || v == WM_RBUTTONDOWN
              || v == WM_MBUTTONDOWN || v == WM_XBUTTONDOWN => {
                CLK_TOTAL.fetch_add(1, Ordering::Relaxed);
                CLK_SESSION.fetch_add(1, Ordering::Relaxed);
            }
            v if v == WM_MOUSEWHEEL || v == WM_MOUSEHWHEEL => {
                SCR_TOTAL.fetch_add(1, Ordering::Relaxed);
                SCR_SESSION.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
    CallNextHookEx(MS_HOOK, code, wp, lp)
}

// ===== タスクバー埋め込み =====
unsafe fn embed_in_taskbar(hwnd: HWND, tb: HWND) {
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
    let _ = SetWindowLongW(hwnd, GWL_EXSTYLE,
        ex | WS_EX_TOOLWINDOW.0 as i32 | WS_EX_NOACTIVATE.0 as i32);
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let _ = SetWindowLongW(hwnd, GWL_STYLE,
        ((style & !WS_POPUP_STYLE) | WS_CHILD_STYLE | WS_CLIPSIBLINGS_STY) as i32);
    let _ = SetParent(hwnd, tb);
}

unsafe fn get_taskbar_rect(tb: HWND) -> Option<RECT> {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: tb, ..Default::default()
    };
    if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) == 0 { None } else { Some(abd.rc) }
}

fn position_at_taskbar() {
    unsafe {
        let state = lock();
        let s = match state.as_ref() { Some(s) => s, None => return };
        if s.dragging { return; }
        let hwnd    = HWND(s.hwnd as *mut _);
        let taskbar = match s.taskbar_hwnd { Some(h) => h, None => return };
        let tb_rect = match get_taskbar_rect(taskbar) { Some(r) => r, None => return };
        let tb_h    = tb_rect.bottom - tb_rect.top;
        let mut tray_left = tb_rect.right;

        let tray_cls = wstr("TrayNotifyWnd");
        if let Ok(tray) = FindWindowExW(taskbar, HWND::default(),
            PCWSTR::from_raw(tray_cls.as_ptr()), PCWSTR::null())
        {
            let mut tr = RECT::default();
            if GetWindowRect(tray, &mut tr).is_ok() { tray_left = tr.left; }
        }

        let w = sc(WIDGET_WIDTH);
        let h = sc(WIDGET_HEIGHT);
        let offset   = s.tray_offset;
        let embedded = s.embedded;
        drop(state);

        if embedded {
            let x = tray_left - tb_rect.left - w - offset;
            let y = (tb_h - h) / 2;
            let _ = MoveWindow(hwnd, x, y, w, h, true);
        } else {
            let x = tray_left - w - offset;
            let y = tb_rect.top + (tb_h - h) / 2;
            let _ = MoveWindow(hwnd, x, y, w, h, true);
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        }
    }
}

// ===== WinEvent: トレイ位置変更 =====
unsafe extern "system" fn on_tray_moved(
    _: HWINEVENTHOOK, _: u32, hwnd: HWND,
    _: i32, _: i32, _: u32, _: u32,
) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let is_tray = lock().as_ref()
        .and_then(|s| s.tray_hwnd).map(|h| h == hwnd).unwrap_or(false);
    if is_tray {
        let ok = {
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            let now = std::time::Instant::now();
            if last.map(|t| now.duration_since(t).as_millis() > 500).unwrap_or(true) {
                *last = Some(now); true
            } else { false }
        };
        if ok { position_at_taskbar(); render_layered(); }
    }
}

// ===== タスクバーウィジェット描画 (UpdateLayeredWindow) =====
fn render_layered() {
    unsafe {
        let (hwnd_val, embedded) = {
            let s = lock();
            match s.as_ref() { Some(s) => (s.hwnd, s.embedded), None => return }
        };
        let hwnd = HWND(hwnd_val as *mut _);
        if hwnd == HWND::default() { return; }
        refresh_dpi(hwnd);

        if !embedded {
            let _ = InvalidateRect(hwnd, None, false);
            return;
        }

        let w = sc(WIDGET_WIDTH);
        let h = sc(WIDGET_HEIGHT);
        let screen_dc = GetDC(hwnd);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize:     std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth:    w,
                biHeight:   -h,
                biPlanes:   1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let mem_dc = CreateCompatibleDC(screen_dc);
        let dib = match CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(h) if !h.is_invalid() => h,
            _ => { let _ = DeleteDC(mem_dc); ReleaseDC(hwnd, screen_dc); return; }
        };
        let old = SelectObject(mem_dc, dib);

        // ── 背景 ──
        let bg = cr(BG_R, BG_G, BG_B);
        let rc = RECT { left: 0, top: 0, right: w, bottom: h };
        fill(mem_dc, &rc, bg);

        // 左端区切り線
        vline(mem_dc, 0, sc(5), h - sc(5), cr(80, 80, 80));

        let kt = KEY_TOTAL.load(Ordering::Relaxed);
        let ct = CLK_TOTAL.load(Ordering::Relaxed);
        let st = SCR_TOTAL.load(Ordering::Relaxed);

        // 3列: 各列に上段ラベル + 下段数値
        let col_w  = (w - sc(4)) / 3;
        let f_lbl  = font(8,  false);
        let f_num  = font(12, true);

        let items: &[(&str, i64, COLORREF)] = &[
            ("KEYS",    kt, cr(100, 210, 120)),
            ("CLICKS",  ct, cr(160, 130, 240)),
            ("SCROLLS", st, cr(230, 160,  60)),
        ];
        for (i, (lbl, val, col)) in items.iter().enumerate() {
            let cx = sc(6) + i as i32 * col_w;
            let cy = h / 2 - sc(9);
            txt(mem_dc, lbl,        cx, cy,        cr(120,120,120), f_lbl);
            txt(mem_dc, &fmt_n(*val), cx, cy + sc(10), *col,          f_num);
        }
        let _ = DeleteObject(f_lbl);
        let _ = DeleteObject(f_num);

        // ── 背景ピクセル→α=1 / コンテンツ→α=255 ──
        let bg_bgr: u32 = (BG_B as u32) | ((BG_G as u32) << 8) | ((BG_R as u32) << 16);
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        for px in pixels.iter_mut() {
            let bgr = *px & 0x00FF_FFFF;
            *px = if bgr == bg_bgr { 0x0100_0000 } else { bgr | 0xFF00_0000 };
        }

        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0,
            SourceConstantAlpha: 255, AlphaFormat: 1 };
        let pt_src = POINT::default();
        let sz     = SIZE { cx: w, cy: h };
        let _ = UpdateLayeredWindow(hwnd, screen_dc, None, Some(&sz),
            mem_dc, Some(&pt_src), COLORREF(0), Some(&blend), ULW_ALPHA);

        SelectObject(mem_dc, old);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(hwnd, screen_dc);
    }
}

// ===== ポップアップ =====
unsafe fn toggle_popup(parent: HWND) {
    if POPUP != HWND::default() && IsWindow(POPUP).as_bool() {
        DestroyWindow(POPUP).ok();
        POPUP = HWND::default();
        return;
    }
    let pw = sc(300);
    let ph = sc(340);
    let mut wr = RECT::default();
    GetWindowRect(parent, &mut wr).ok();
    let hinstance = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
    let cls = wstr("KCPopup");
    if let Ok(hwnd) = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        PCWSTR::from_raw(cls.as_ptr()), PCWSTR::null(),
        WS_POPUP | WS_VISIBLE,
        wr.left, wr.top - ph - sc(6), pw, ph,
        HWND::default(), HMENU::default(), hinstance, None,
    ) {
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 252, LWA_ALPHA).ok();
        POPUP = hwnd;
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe fn paint_popup(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let w = rc.right;
    let h = rc.bottom;

    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let ob  = SelectObject(mem, bmp);

    // ── 背景 ──
    let bg    = cr(POP_R, POP_G, POP_B);
    let bg2   = cr(34, 34, 34);      // カード背景
    let sep   = cr(52, 52, 52);      // 区切り線
    let white = cr(230, 230, 230);
    let dim   = cr(130, 130, 130);
    let dim2  = cr(80,  80,  80);
    fill(mem, &rc, bg);

    // 外枠
    let pen = CreatePen(PS_SOLID, 1, cr(55, 55, 55));
    let op  = SelectObject(mem, pen);
    let nb  = GetStockObject(NULL_BRUSH);
    let obr = SelectObject(mem, nb);
    let _ = Rectangle(mem, 0, 0, w, h);
    SelectObject(mem, op);
    SelectObject(mem, obr);
    let _ = DeleteObject(pen);

    let f_title  = font(13, true);
    let f_label  = font(9,  false);
    let f_num    = font(22, true);
    let f_sub    = font(9,  false);
    let f_small  = font(8,  false);

    let m  = sc(12);  // margin
    let mut y = 0i32;

    // ── ヘッダー ──
    let hdr = RECT { left: 0, top: 0, right: w, bottom: sc(38) };
    fill(mem, &hdr, cr(18, 18, 18));
    txt(mem, "KeyCounter", m, sc(11), cr(200, 200, 200), f_title);
    txt_right(mem, "v1.0", w - m, sc(13), dim2, f_small);
    hline(mem, 0, w, sc(38), sep);
    y = sc(38) + sc(10);

    // ── 3つのスタット ──
    let stats: &[(&str, i64, i64, COLORREF)] = &[
        ("キーボード",   KEY_TOTAL.load(Ordering::Relaxed), KEY_SESSION.load(Ordering::Relaxed), cr(100, 210, 120)),
        ("マウスクリック", CLK_TOTAL.load(Ordering::Relaxed), CLK_SESSION.load(Ordering::Relaxed), cr(160, 130, 240)),
        ("スクロール",   SCR_TOTAL.load(Ordering::Relaxed), SCR_SESSION.load(Ordering::Relaxed), cr(230, 160,  60)),
    ];

    for (label, total, session, col) in stats {
        let card = RECT { left: m, top: y, right: w - m, bottom: y + sc(60) };
        fill(mem, &card, bg2);

        // 左のアクセントライン
        let accent_bar = RECT { left: m, top: y + sc(8), right: m + sc(3), bottom: y + sc(52) };
        fill(mem, &accent_bar, *col);

        // ラベル
        txt(mem, label, m + sc(10), y + sc(8), dim, f_label);

        // 合計
        txt(mem, &fmt_n(*total), m + sc(10), y + sc(20), *col, f_num);

        // セッション (右寄せ)
        txt_right(mem, &format!("今回  {}", fmt_n(*session)),
            w - m - sc(4), y + sc(46), dim, f_sub);

        y += sc(64);
    }

    // ── 区切り ──
    hline(mem, m, w - m, y, sep);
    y += sc(10);

    // ── リセット情報 ──
    let rd = RESET_DATE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let rd_text = if rd.is_empty() { "リセット履歴なし".to_string() } else { rd };
    txt(mem, "最終リセット", m, y, dim2, f_small);
    txt(mem, &rd_text, m, y + sc(11), dim, f_sub);
    y += sc(28);

    // ── 区切り ──
    hline(mem, m, w - m, y, sep);
    y += sc(10);

    // ── 設定 ──
    let startup = is_startup_enabled();
    let chk     = if startup { "☑" } else { "☐" };
    txt(mem, &format!("{}  Windowsと一緒に起動", chk), m, y, dim, f_sub);
    y += sc(10);

    // ── フッターヒント ──
    hline(mem, 0, w, h - sc(22), sep);
    let foot = RECT { left: 0, top: h - sc(22), right: w, bottom: h };
    fill(mem, &foot, cr(18, 18, 18));
    txt(mem, "左クリック: 閉じる   右クリック: メニュー", m, h - sc(16), dim2, f_small);

    let _ = BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
    SelectObject(mem, ob);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
    for f in [f_title, f_label, f_num, f_sub, f_small] {
        let _ = DeleteObject(f);
    }
    let _ = EndPaint(hwnd, &ps);
}

// ===== ウィンドウプロシージャ =====
unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            refresh_dpi(hwnd);

            let hinstance = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
            KB_HOOK = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hinstance, 0).unwrap_or_default();
            MS_HOOK = SetWindowsHookExW(WH_MOUSE_LL,    Some(ms_proc), hinstance, 0).unwrap_or_default();

            let tb_cls = wstr("Shell_TrayWnd");
            if let Ok(tb) = FindWindowW(PCWSTR::from_raw(tb_cls.as_ptr()), PCWSTR::null()) {
                let tr_cls = wstr("TrayNotifyWnd");
                let tray = FindWindowExW(tb, HWND::default(),
                    PCWSTR::from_raw(tr_cls.as_ptr()), PCWSTR::null())
                    .ok().filter(|h| *h != HWND::default());

                embed_in_taskbar(hwnd, tb);

                let hook = tray.map(|th| {
                    let tid = GetWindowThreadProcessId(th, None);
                    SetWinEventHook(EVENT_OBJ_LOCCHANGE, EVENT_OBJ_LOCCHANGE,
                        None, Some(on_tray_moved), 0, tid, WINEVENT_OUTOFCTX)
                });

                let mut s = lock();
                if let Some(s) = s.as_mut() {
                    s.hwnd = hwnd.0 as isize;
                    s.taskbar_hwnd = Some(tb);
                    s.tray_hwnd    = tray;
                    s.hook         = hook;
                    s.embedded     = true;
                }
            } else {
                if let Some(s) = lock().as_mut() { s.hwnd = hwnd.0 as isize; }
            }

            position_at_taskbar();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            render_layered();
            SetTimer(hwnd, 1, 400, None);
            SetTimer(hwnd, 2, 10_000, None);
            LRESULT(0)
        }

        WM_TIMER => {
            if wp.0 == 1 {
                render_layered();
                if POPUP != HWND::default() && IsWindow(POPUP).as_bool() {
                    let _ = InvalidateRect(POPUP, None, false);
                }
            }
            if wp.0 == 2 { save_data(); }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            EndPaint(hwnd, &ps);
            LRESULT(0)
        }

        WM_LBUTTONDOWN => {
            let mx = (lp.0 & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            if mx >= rc.right - sc(14) {
                save_data(); PostQuitMessage(0); return LRESULT(0);
            }
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor).ok();
            if let Some(s) = lock().as_mut() {
                s.dragging     = true;
                s.drag_mouse_x = cursor.x;
                s.drag_offset  = s.tray_offset;
            }
            let _ = SetCapture(hwnd);
            toggle_popup(hwnd);
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            if lock().as_ref().map(|s| s.dragging).unwrap_or(false) {
                let mut cursor = POINT::default();
                GetCursorPos(&mut cursor).ok();
                let (sx, so) = lock().as_ref()
                    .map(|s| (s.drag_mouse_x, s.drag_offset)).unwrap_or((0,0));
                let new = so - (cursor.x - sx);
                if let Some(s) = lock().as_mut() { s.tray_offset = new; }
                position_at_taskbar();
                render_layered();
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            if let Some(s) = lock().as_mut() { s.dragging = false; }
            let _ = ReleaseCapture();
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            let menu = CreatePopupMenu().unwrap_or_default();
            let _ = AppendMenuW(menu, MF_STRING, IDM_RESET,
                PCWSTR::from_raw(wstr("カウントをリセット").as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let startup_flag = if is_startup_enabled() { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, startup_flag, IDM_STARTUP,
                PCWSTR::from_raw(wstr("Windowsと一緒に起動").as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, IDM_RESETPOS,
                PCWSTR::from_raw(wstr("位置をリセット").as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT,
                PCWSTR::from_raw(wstr("終了").as_ptr()));

            let mut pt = POINT::default();
            GetCursorPos(&mut pt).ok();
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
            let _ = DestroyMenu(menu);
            LRESULT(0)
        }

        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                IDM_RESET => {
                    if MessageBoxW(hwnd,
                        PCWSTR::from_raw(wstr("全カウントをリセットしますか？").as_ptr()),
                        PCWSTR::from_raw(wstr("KeyCounter").as_ptr()),
                        MB_YESNO | MB_ICONQUESTION).0 == IDYES.0 as i32
                    {
                        for a in [&KEY_TOTAL,&CLK_TOTAL,&SCR_TOTAL,
                                  &KEY_SESSION,&CLK_SESSION,&SCR_SESSION] {
                            a.store(0, Ordering::Relaxed);
                        }
                        set_reset_date_now();
                        save_data();
                        render_layered();
                    }
                }
                IDM_STARTUP => { set_startup(!is_startup_enabled()); }
                IDM_RESETPOS => {
                    if let Some(s) = lock().as_mut() { s.tray_offset = 0; }
                    position_at_taskbar();
                    render_layered();
                }
                IDM_EXIT => { save_data(); PostQuitMessage(0); }
                _ => {}
            }
            LRESULT(0)
        }

        WM_DISPLAYCHANGE | 0x02E0 => {
            if msg == 0x02E0 {
                CURRENT_DPI.store((wp.0 & 0xFFFF) as u32, Ordering::Relaxed);
            }
            refresh_dpi(hwnd);
            position_at_taskbar();
            render_layered();
            LRESULT(0)
        }

        WM_DESTROY => {
            save_data();
            KillTimer(hwnd, 1).ok();
            KillTimer(hwnd, 2).ok();
            if let Some(s) = lock().as_ref() {
                if let Some(h) = s.hook { let _ = UnhookWinEvent(h); }
            }
            UnhookWindowsHookEx(KB_HOOK).ok();
            UnhookWindowsHookEx(MS_HOOK).ok();
            PostQuitMessage(0);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ===== ポップアッププロシージャ =====
unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => { paint_popup(hwnd); LRESULT(0) }
        WM_LBUTTONDOWN => {
            DestroyWindow(hwnd).ok(); POPUP = HWND::default(); LRESULT(0)
        }
        WM_RBUTTONUP => {
            let menu = CreatePopupMenu().unwrap_or_default();
            let _ = AppendMenuW(menu, MF_STRING, IDM_RESET,
                PCWSTR::from_raw(wstr("カウントをリセット").as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT,
                PCWSTR::from_raw(wstr("終了").as_ptr()));
            let mut pt = POINT::default();
            GetCursorPos(&mut pt).ok();
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
            let _ = DestroyMenu(menu);
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                IDM_RESET => {
                    if MessageBoxW(hwnd,
                        PCWSTR::from_raw(wstr("全カウントをリセットしますか？").as_ptr()),
                        PCWSTR::from_raw(wstr("KeyCounter").as_ptr()),
                        MB_YESNO | MB_ICONQUESTION).0 == IDYES.0 as i32
                    {
                        for a in [&KEY_TOTAL,&CLK_TOTAL,&SCR_TOTAL,
                                  &KEY_SESSION,&CLK_SESSION,&SCR_SESSION] {
                            a.store(0, Ordering::Relaxed);
                        }
                        set_reset_date_now();
                        save_data();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                IDM_EXIT => {
                    save_data();
                    DestroyWindow(hwnd).ok();
                    POPUP = HWND::default();
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_KILLFOCUS | WM_DESTROY => {
            if msg == WM_KILLFOCUS { DestroyWindow(hwnd).ok(); }
            POPUP = HWND::default(); LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ===== エントリポイント =====
fn main() {
    load_data();
    unsafe {
        {
            let mut s = lock();
            *s = Some(State {
                hwnd: 0, taskbar_hwnd: None, tray_hwnd: None, hook: None,
                embedded: false, dragging: false,
                drag_mouse_x: 0, drag_offset: 0, tray_offset: 0,
            });
        }

        let hinstance = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();

        // ウィジェットクラス
        let cls = wstr("KeyCounter");
        let mut wc = WNDCLASSEXW::default();
        wc.cbSize        = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.style         = CS_HREDRAW | CS_VREDRAW;
        wc.lpfnWndProc   = Some(wnd_proc);
        wc.hInstance     = hinstance.into();
        wc.hbrBackground = CreateSolidBrush(cr(BG_R, BG_G, BG_B));
        wc.lpszClassName = PCWSTR::from_raw(cls.as_ptr());
        wc.hCursor       = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        RegisterClassExW(&wc);

        // ポップアップクラス
        let pcls = wstr("KCPopup");
        let mut pc = WNDCLASSEXW::default();
        pc.cbSize        = std::mem::size_of::<WNDCLASSEXW>() as u32;
        pc.style         = CS_HREDRAW | CS_VREDRAW;
        pc.lpfnWndProc   = Some(popup_proc);
        pc.hInstance     = hinstance.into();
        pc.hbrBackground = CreateSolidBrush(cr(POP_R, POP_G, POP_B));
        pc.lpszClassName = PCWSTR::from_raw(pcls.as_ptr());
        pc.hCursor       = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        RegisterClassExW(&pc);

        let _ = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            PCWSTR::from_raw(cls.as_ptr()), PCWSTR::null(),
            WS_POPUP, 0, 0, sc(WIDGET_WIDTH), sc(WIDGET_HEIGHT),
            HWND::default(), HMENU::default(), hinstance, None,
        ).expect("CreateWindowExW failed");

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
