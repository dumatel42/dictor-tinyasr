use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, GetDC, ReleaseDC,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO, LoadIconW};
use windows::core::PCWSTR;

pub fn app_icon(instance: HINSTANCE) -> HICON {
    unsafe { LoadIconW(Some(instance), PCWSTR(101_usize as *const u16)) }.unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconState {
    Idle,
    Listening,
    Paused,
}

/// Программно генерирует 32x32 ARGB HICON без внешних `.ico` файлов.
pub fn create_status_icon(state: IconState) -> Result<HICON, String> {
    const SIZE: usize = 32;
    let mut pixels = vec![0_u32; SIZE * SIZE];

    let (bg_r, bg_g, bg_b) = match state {
        IconState::Idle => (24_u8, 28_u8, 36_u8),
        IconState::Listening => (16_u8, 128_u8, 112_u8),
        IconState::Paused => (95_u8, 86_u8, 72_u8),
    };
    let (fg_r, fg_g, fg_b) = match state {
        IconState::Idle => (236_u8, 242_u8, 250_u8),
        IconState::Listening => (255_u8, 255_u8, 255_u8),
        IconState::Paused => (220_u8, 220_u8, 220_u8),
    };

    let center = (SIZE as f32 - 1.0) / 2.0;
    let outer_r = 14.2_f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();

            // Сглаженный круг фона
            let alpha_bg = ((outer_r + 0.8 - dist).clamp(0.0, 1.0) * 255.0) as u8;
            if alpha_bg == 0 {
                continue;
            }

            // 3 вертикальные полоски звуковой волны внутри круга (знак голосовой диктовки)
            let in_bar_left = (8..=10).contains(&x) && (12..=19).contains(&y);
            let in_bar_mid = (14..=17).contains(&x) && (7..=24).contains(&y);
            let in_bar_right = (21..=23).contains(&x) && (11..=20).contains(&y);
            let is_fg = in_bar_left || in_bar_mid || in_bar_right;

            let (r, g, b) = if is_fg {
                (fg_r, fg_g, fg_b)
            } else {
                (bg_r, bg_g, bg_b)
            };

            // BGRA premultiplied-compatible for CreateDIBSection 32bpp
            let a = alpha_bg as u32;
            let pr = ((r as u32) * a) / 255;
            let pg = ((g as u32) * a) / 255;
            let pb = ((b as u32) * a) / 255;
            pixels[y * SIZE + x] = (a << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }

    unsafe {
        let hdc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE as i32,
                biHeight: -(SIZE as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("CreateDIBSection failed: {e}"))?;
        let _ = ReleaseDC(None, hdc);

        if bits.is_null() {
            let _ = DeleteObject(hbm_color.into());
            return Err("DIB bits null".into());
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());

        let hbm_mask = CreateBitmap(SIZE as i32, SIZE as i32, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&icon_info).map_err(|e| format!("CreateIconIndirect: {e}"));
        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());
        hicon
    }
}
