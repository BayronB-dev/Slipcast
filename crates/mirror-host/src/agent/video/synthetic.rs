//! Imágenes de prueba en lugar del escritorio, para pruebas y mediciones.

use super::convert::Rotation;
use super::cursor::{to_rgba, RawShape, ShapeKind};
use super::gpu::Gpu;
use super::screens::{Layout, Place};
use super::source::{Image, Pointer, Source, Surface, Trouble, Update};
use super::SurfaceRect;
use anyhow::{anyhow, ensure, Context, Result};
use mirror_core::clock::mono_us;
use mirror_proto::session::{DesktopState, MonitorInfo};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Gdi::*;

/// Página de texto de verdad, dibujada en memoria: lo más difícil de comprimir
/// que suele haber en un escritorio.
pub struct Page {
    pub width: u32,
    pub height: u32,
    /// 0xRRGGBB por filas.
    pub pixels: Vec<u32>,
}

impl Page {
    pub fn text(width: u32, height: u32, seed: u32) -> Self {
        const WORDS: [&str; 16] = [
            "latencia",
            "pantalla",
            "fn",
            "let",
            "cuadro",
            "codificar",
            "enviar",
            "match",
            "archivo",
            "0x1F",
            "servidor",
            "=>",
            "teclado",
            "ñandú",
            "más",
            "cañón",
        ];
        let mut state = seed | 1;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as usize % limit
        };
        let area = RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 };
        let pixels = unsafe {
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: area.right,
                    biHeight: -area.bottom,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("sin memoria para la imagen de prueba");
            let old_bitmap = SelectObject(dc, bitmap.into());
            FillRect(dc, &area, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            SetBkMode(dc, TRANSPARENT);
            let font = CreateFontW(
                17,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let old_font = SelectObject(dc, font.into());
            for y in (4..area.bottom).step_by(23) {
                let mut x = 40;
                let end = area.right - 60 - random(width as usize / 2) as i32;
                while x < end {
                    let word: Vec<u16> = WORDS[random(WORDS.len())].encode_utf16().collect();
                    SetTextColor(dc, COLORREF([0x202020, 0x202020, 0x9A3412, 0x1D4ED8][random(4)]));
                    let _ = TextOutW(dc, x, y, &word);
                    let mut size = SIZE::default();
                    let _ = GetTextExtentPoint32W(dc, &word, &mut size);
                    x += size.cx.max(4) + 7;
                }
            }
            let _ = GdiFlush();
            let pixels =
                std::slice::from_raw_parts(bits.cast::<u32>(), width as usize * height as usize).to_vec();
            SelectObject(dc, old_font);
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            pixels
        };
        Self { width, height, pixels }
    }

    /// Las filas visibles al desplazar la página hasta `top`.
    pub fn view(&self, top: u32, height: u32) -> &[u32] {
        let row = self.width as usize;
        &self.pixels[top as usize * row..(top + height) as usize * row]
    }
}

/// Un escritorio de mentira. Se puede cambiar mientras se transmite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub size: (u32, u32),
    pub refresh_hz: u32,
    /// Filas que se desplaza en cada refresco; con 0 se queda quieta.
    pub scroll: u32,
    /// Qué otra parte de la página se ve. Cambiarla es como pasar a otra ventana.
    pub window: u32,
    pub pointer: Pointer,
    /// La pantalla duerme: se puede abrir, pero no entrega ninguna imagen.
    pub asleep: bool,
    /// Hay a la vista algo que no se puede capturar.
    pub denied: bool,
    pub unplugged: bool,
    /// La tarjeta gráfica da error a todo.
    pub broken: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            size: (1920, 1080),
            refresh_hz: 165,
            scroll: 0,
            window: 0,
            pointer: Pointer { x: 100, y: 100, visible: true },
            asleep: false,
            denied: false,
            unplugged: false,
            broken: false,
        }
    }
}

/// Se comporta como la captura real: al abrir entrega primero el cursor y luego
/// la imagen completa, y después solo avisa de los cambios.
pub struct SyntheticSource {
    scene: Arc<Mutex<Scene>>,
    page: Option<(Page, ID3D11Texture2D)>,
    /// Filas que lleva desplazadas. Abrirla otra vez no mueve la página de sitio.
    scrolled: u32,
    view: Option<View>,
}

struct View {
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    size: (u32, u32),
    next_us: u64,
    pointer: Option<Pointer>,
    /// La ventana que se ve; `None` si todavía no se ha pintado nada.
    window: Option<u32>,
}

impl SyntheticSource {
    pub fn new(scene: Arc<Mutex<Scene>>) -> Self {
        Self { scene, page: None, scrolled: 0, view: None }
    }
}

impl Source for SyntheticSource {
    fn place(&mut self, monitor: u8) -> Result<Place> {
        Layout::read()?.place(monitor).context("no hay ninguna tarjeta gráfica")
    }

    fn open(&mut self, gpu: &Gpu, _monitor: u8) -> Result<Surface, Trouble> {
        self.close();
        let scene = self.scene.lock().clone();
        if scene.denied {
            return Err(Trouble::Denied);
        }
        if scene.unplugged {
            return Err(Trouble::NoScreen);
        }
        if scene.broken {
            return Err(Trouble::Failed(anyhow!("avería de prueba")));
        }
        let (width, height) = scene.size;
        if self.page.as_ref().is_none_or(|(page, _)| (page.width, page.height) != (width, height * 3)) {
            let page = Page::text(width, height * 3, 11);
            let texture = texture(gpu, width, height * 3, &page.pixels)?;
            self.page = Some((page, texture));
        }
        self.view = Some(View {
            context: gpu.context.clone(),
            texture: texture(gpu, width, height, &vec![0; (width * height) as usize])?,
            size: scene.size,
            next_us: 0,
            pointer: None,
            window: None,
        });
        Ok(Surface {
            rect: SurfaceRect { left: 0, top: 0, width, height },
            rotation: Rotation::None,
            refresh_us: 1_000_000 / scene.refresh_hz.max(1) as u64,
            monitor: 0,
        })
    }

    fn next(&mut self, timeout: Duration) -> Result<Update, Trouble> {
        let scene = self.scene.lock().clone();
        let (Some(view), Some((_, page))) = (&mut self.view, &self.page) else { return Err(Trouble::Lost) };
        if scene.denied || scene.unplugged || scene.size != view.size {
            return Err(Trouble::Lost);
        }
        if scene.broken {
            return Err(Trouble::Failed(anyhow!("avería de prueba")));
        }
        if view.pointer != Some(scene.pointer) {
            let first = view.pointer.replace(scene.pointer).is_none();
            return Ok(Update {
                pointer: view.pointer,
                shape: first.then(|| to_rgba(&ARROW)).flatten(),
                image: None,
            });
        }

        let now = mono_us();
        let still = scene.asleep || (view.window == Some(scene.window) && scene.scroll == 0);
        if still || view.next_us > now + timeout.as_micros() as u64 {
            std::thread::sleep(timeout);
            return Ok(Update::default());
        }
        std::thread::sleep(Duration::from_micros(view.next_us.saturating_sub(now)));
        let period = 1_000_000 / scene.refresh_hz.max(1) as u64;
        view.next_us = (view.next_us + period).max(mono_us());
        view.window = Some(scene.window);
        self.scrolled += scene.scroll;
        let (width, height) = view.size;
        // Un poco más que la altura: así no coinciden ni las líneas de texto.
        let top = (self.scrolled + scene.window * (height + 7)) % (height * 2);
        let rows = D3D11_BOX { left: 0, top, front: 0, right: width, bottom: top + height, back: 1 };
        unsafe { view.context.CopySubresourceRegion(&view.texture, 0, 0, 0, 0, page, 0, Some(&rows)) };
        let image = Image { texture: view.texture.clone(), presented_us: mono_us(), changed: 1.0 };
        Ok(Update { image: Some(image), ..Default::default() })
    }

    fn close(&mut self) {
        self.view = None;
    }

    fn outdated(&self) -> bool {
        false
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        let scene = self.scene.lock().clone();
        vec![MonitorInfo {
            index: 0,
            name: "Pantalla 1".into(),
            width: scene.size.0 as u16,
            height: scene.size.1 as u16,
            refresh_hz: scene.refresh_hz as u16,
            primary: true,
        }]
    }

    fn desktop(&self) -> DesktopState {
        DesktopState { secure: self.scene.lock().denied, locked: false, user_session: true }
    }
}

const ARROW: RawShape<'static> = RawShape {
    kind: ShapeKind::Color,
    width: 2,
    height: 2,
    pitch: 8,
    hot_x: 0,
    hot_y: 0,
    data: &[0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0],
};

/// Textura como las que entrega la captura. `pixels` son 0xRRGGBB por filas.
pub fn texture(gpu: &Gpu, width: u32, height: u32, pixels: &[u32]) -> Result<ID3D11Texture2D> {
    ensure!(pixels.len() == width as usize * height as usize, "la imagen no mide {width}x{height}");
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: width * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    unsafe { gpu.device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }?;
    texture.context("D3D11 no devolvió la textura")
}
