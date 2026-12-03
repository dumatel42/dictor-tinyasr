use windows::Win32::Foundation::{
    COLORREF, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget,
    ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

const OVERLAY_CLASS: &str = "TinyASRDesktopOverlayPill";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayPhase {
    Hidden,
    Starting,
    Listening,
    Finalizing,
    Notice(String),
    Error(String),
}

#[derive(Clone, Debug)]
pub struct OverlayModel {
    pub phase: OverlayPhase,
    pub level_rms: f32,
    pub live_text: String,
    pub show_live_text: bool,
}

impl Default for OverlayModel {
    fn default() -> Self {
        Self {
            phase: OverlayPhase::Hidden,
            level_rms: 0.0,
            live_text: String::new(),
            show_live_text: true,
        }
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Плавающая мини-панель поверх всех окон без перехвата фокуса клавиатуры.
pub struct OverlayWindow {
    hwnd: HWND,
    _d2d_factory: ID2D1Factory,
    dc_target: ID2D1DCRenderTarget,
    text_format: IDWriteTextFormat,
    hint_format: IDWriteTextFormat,
    model: OverlayModel,
    bar_history: [f32; 7],
    tick: usize,
}

impl OverlayWindow {
    pub fn create() -> Result<Self, String> {
        unsafe {
            let hinst: HMODULE =
                GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let class_w = wide_null(OVERLAY_CLASS);

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                PCWSTR(class_w.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                520,
                74,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW overlay failed: {e}"))?;

            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let dc_target = d2d_factory
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("CreateDCRenderTarget failed: {e}"))?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory failed: {e}"))?;

            let font_name = wide_null("Segoe UI");
            let locale = wide_null("ru-RU");

            let text_format = dwrite
                .CreateTextFormat(
                    PCWSTR(font_name.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
                    14.0,
                    PCWSTR(locale.as_ptr()),
                )
                .map_err(|e| format!("CreateTextFormat failed: {e}"))?;
            let _ = text_format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = text_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = text_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

            let hint_format = dwrite
                .CreateTextFormat(
                    PCWSTR(font_name.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_FONT_STYLE_NORMAL,
                    windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
                    12.5,
                    PCWSTR(locale.as_ptr()),
                )
                .map_err(|e| format!("CreateTextFormat hint failed: {e}"))?;
            let _ = hint_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            Ok(Self {
                hwnd,
                _d2d_factory: d2d_factory,
                dc_target,
                text_format,
                hint_format,
                model: OverlayModel::default(),
                bar_history: [0.12; 7],
                tick: 0,
            })
        }
    }

    pub fn update(&mut self, model: OverlayModel) {
        self.model = model;
        self.tick = self.tick.wrapping_add(1);

        // Сдвигаем историю баров волны для живой анимации
        self.bar_history.rotate_left(1);
        let jitter = ((self.tick % 3) as f32) * 0.06;
        self.bar_history[6] = (self.model.level_rms + jitter).clamp(0.10, 1.0);

        if self.model.phase == OverlayPhase::Hidden {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }

        self.render_and_show();
    }

    pub fn hide(&mut self) {
        self.model.phase = OverlayPhase::Hidden;
        self.model.live_text.clear();
        self.model.level_rms = 0.0;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn render_and_show(&self) {
        unsafe {
            let hmon = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(hmon, &mut mi);
            let work = mi.rcWork;

            let mut dpi = 0;
            let mut dpi_y = 0;
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_err() {
                dpi = GetDpiForWindow(self.hwnd).max(96);
            }
            let dpi = dpi as f32;
            let scale = dpi / 96.0;

            let status_message = matches!(
                self.model.phase,
                OverlayPhase::Notice(_) | OverlayPhase::Error(_)
            );
            let compact = !self.model.show_live_text && !status_message;
            let (dip_w, dip_h) = if compact {
                (210.0_f32, 48.0_f32)
            } else {
                (520.0_f32, 74.0_f32)
            };

            let px_w = (dip_w * scale).round() as i32;
            let px_h = (dip_h * scale).round() as i32;

            let x = work.left + ((work.right - work.left) - px_w) / 2;
            let margin_bottom = (22.0 * scale).round() as i32;
            let y = work.bottom - px_h - margin_bottom;

            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: px_w,
                    biHeight: -px_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(hbm) =
                CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return;
            };
            let old_bm = SelectObject(mem_dc, hbm.into());

            let bind_rc = RECT {
                left: 0,
                top: 0,
                right: px_w,
                bottom: px_h,
            };
            self.dc_target.SetDpi(dpi, dpi);
            if self.dc_target.BindDC(mem_dc, &bind_rc).is_ok() {
                self.dc_target.BeginDraw();
                self.dc_target.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                // Фон-пилюля
                let bg_color = match &self.model.phase {
                    OverlayPhase::Error(_) => D2D1_COLOR_F {
                        r: 0.24,
                        g: 0.08,
                        b: 0.09,
                        a: 0.94,
                    },
                    _ => D2D1_COLOR_F {
                        r: 0.09,
                        g: 0.10,
                        b: 0.13,
                        a: 0.94,
                    },
                };
                let border_color = match &self.model.phase {
                    OverlayPhase::Listening => D2D1_COLOR_F {
                        r: 0.20,
                        g: 0.78,
                        b: 0.62,
                        a: 0.75,
                    },
                    OverlayPhase::Starting | OverlayPhase::Finalizing | OverlayPhase::Notice(_) => {
                        D2D1_COLOR_F {
                            r: 0.40,
                            g: 0.65,
                            b: 0.98,
                            a: 0.75,
                        }
                    }
                    OverlayPhase::Error(_) => D2D1_COLOR_F {
                        r: 0.90,
                        g: 0.35,
                        b: 0.35,
                        a: 0.85,
                    },
                    OverlayPhase::Hidden => bg_color,
                };

                if let (
                    Ok(bg_brush),
                    Ok(border_brush),
                    Ok(bar_brush),
                    Ok(text_brush),
                    Ok(hint_brush),
                ) = (
                    self.dc_target.CreateSolidColorBrush(&bg_color, None),
                    self.dc_target.CreateSolidColorBrush(&border_color, None),
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.25,
                            g: 0.86,
                            b: 0.68,
                            a: 0.95,
                        },
                        None,
                    ),
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.95,
                            g: 0.96,
                            b: 0.98,
                            a: 1.0,
                        },
                        None,
                    ),
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.66,
                            g: 0.70,
                            b: 0.78,
                            a: 0.95,
                        },
                        None,
                    ),
                ) {
                    let radius = dip_h * 0.45;
                    let pill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 1.5,
                            top: 1.5,
                            right: dip_w - 1.5,
                            bottom: dip_h - 1.5,
                        },
                        radiusX: radius,
                        radiusY: radius,
                    };
                    self.dc_target.FillRoundedRectangle(&pill, &bg_brush);
                    self.dc_target
                        .DrawRoundedRectangle(&pill, &border_brush, 1.3, None);

                    // Волна микрофона слева (7 вертикальных столбиков)
                    let wave_x0 = 20.0_f32;
                    let wave_cy = dip_h / 2.0;
                    let max_bar_h = dip_h - 24.0;
                    for (idx, &lvl) in self.bar_history.iter().enumerate() {
                        let weight = match idx {
                            3 => 1.0,
                            2 | 4 => 0.82,
                            1 | 5 => 0.62,
                            _ => 0.45,
                        };
                        let bh = (6.0 + max_bar_h * lvl * weight).clamp(5.0, max_bar_h);
                        let bx = wave_x0 + (idx as f32) * 7.0;
                        let bar = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bx,
                                top: wave_cy - bh / 2.0,
                                right: bx + 4.0,
                                bottom: wave_cy + bh / 2.0,
                            },
                            radiusX: 2.0,
                            radiusY: 2.0,
                        };
                        self.dc_target.FillRoundedRectangle(&bar, &bar_brush);
                    }

                    // Текстовая область справа
                    let text_rect = D2D_RECT_F {
                        left: 82.0,
                        top: 8.0,
                        right: dip_w - 18.0,
                        bottom: dip_h - 8.0,
                    };

                    let display = match &self.model.phase {
                        OverlayPhase::Error(msg) | OverlayPhase::Notice(msg) => {
                            tail_chars(msg, 120)
                        }
                        OverlayPhase::Starting => "Открываю микрофон...".to_string(),
                        OverlayPhase::Finalizing
                            if !self.model.show_live_text
                                || self.model.live_text.trim().is_empty() =>
                        {
                            "Распознавание...".to_string()
                        }
                        OverlayPhase::Listening if !self.model.show_live_text => {
                            "Идёт диктовка...".to_string()
                        }
                        _ if self.model.live_text.trim().is_empty() => {
                            "Слушаю... (Esc — отмена)".to_string()
                        }
                        _ => tail_chars(&self.model.live_text, 125),
                    };

                    let is_hint = self.model.live_text.trim().is_empty() && !status_message;
                    let fmt = if is_hint {
                        &self.hint_format
                    } else {
                        &self.text_format
                    };
                    let brush = if is_hint { &hint_brush } else { &text_brush };
                    let wtext: Vec<u16> = display.encode_utf16().collect();
                    self.dc_target.DrawText(
                        &wtext,
                        fmt,
                        &text_rect,
                        brush,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                let _ = self.dc_target.EndDraw(None, None);
            }

            let dst_pt = POINT { x, y };
            let src_pt = POINT { x: 0, y: 0 };
            let sz = SIZE { cx: px_w, cy: px_h };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let _ = UpdateLayeredWindow(
                self.hwnd,
                Some(screen_dc),
                Some(&dst_pt),
                Some(&sz),
                Some(mem_dc),
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);

            SelectObject(mem_dc, old_bm);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
        }
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    let skip = total.saturating_sub(max_chars.saturating_sub(3));
    let tail: String = s.chars().skip(skip).collect();
    // Подрезаем по пробелу, чтобы не обрывать первое видимое слово посередине, если есть пробел рядом.
    if let Some(pos) = tail.find(' ')
        && pos < 16
    {
        return format!("...{}", tail[pos + 1..].trim_start());
    }
    format!("...{tail}")
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
