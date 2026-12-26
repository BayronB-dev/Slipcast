//! Del escritorio en BGRA a NV12, el formato que admiten todos los codificadores.
//!
//! NVENC acepta BGRA, pero lo convierte con CUDA y en BT.601. Hacerlo aquí deja
//! elegir BT.709, escalar y enderezar pantallas giradas en la misma pasada.

use super::explain;
use super::gpu::Gpu;
use super::screens::NVIDIA;
use anyhow::{anyhow, bail, Context, Result};
use mirror_proto::language::{both, Both};
use std::ffi::CStr;
use std::sync::OnceLock;
use windows::core::PCSTR;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Por debajo de esto hay tarjetas que no codifican: NVENC pide 145x49 en H.264, y otras 128 filas.
const MIN_SIZE: (u32, u32) = (160, 128);

/// Giro de la pantalla respecto a la superficie que entrega Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rotation {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    pub fn from_dxgi(rotation: DXGI_MODE_ROTATION) -> Self {
        match rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Self::Quarter,
            DXGI_MODE_ROTATION_ROTATE180 => Self::Half,
            DXGI_MODE_ROTATION_ROTATE270 => Self::ThreeQuarters,
            _ => Self::None,
        }
    }

    /// Tamaño de una superficie una vez girada, o al revés.
    pub fn turn(self, (width, height): (u32, u32)) -> (u32, u32) {
        match self {
            Self::None | Self::Half => (width, height),
            Self::Quarter | Self::ThreeQuarters => (height, width),
        }
    }
}

/// Mayor tamaño par que cabe en `max` sin deformar ni agrandar.
pub fn fit(source: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let (width, height) = (source.0.max(2) as f64, source.1.max(2) as f64);
    let fitting = (max.0 as f64 / width).min(max.1 as f64 / height);
    let usable = (MIN_SIZE.0 as f64 / width).max(MIN_SIZE.1 as f64 / height);
    let scale = fitting.max(usable);
    if scale >= 1.0 {
        // Con un lado impar se pierde una fila o columna, pero nada se emborrona.
        return (width as u32 & !1, height as u32 & !1);
    }
    let even = |side: f64| ((side * scale / 2.0).round() as u32).max(1) * 2;
    (even(width), even(height))
}

/// Igual que `Geometry` en `convert.hlsl`.
#[repr(C)]
struct Geometry {
    seen_size: [i32; 2],
    scale: [f32; 2],
    texel: [f32; 2],
    turns: u32,
    unused: u32,
}

pub struct Converter {
    vertex: ID3D11VertexShader,
    passes: Vec<Pass>,
    geometry: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    output: ID3D11Texture2D,
}

struct Pass {
    shader: ID3D11PixelShader,
    /// Lo que dejó la anterior, si lo necesita.
    source: Option<ID3D11ShaderResourceView>,
    target: ID3D11RenderTargetView,
    viewport: D3D11_VIEWPORT,
}

impl Converter {
    /// `surface` es el tamaño de las texturas de entrada, sin girar.
    pub fn new(gpu: &Gpu, surface: (u32, u32), rotation: Rotation, target: (u32, u32)) -> Result<Self> {
        let shaders = Shaders::get()?;
        let device = &gpu.device;
        let seen = rotation.turn(surface);
        let exact = rotation == Rotation::None && target == (seen.0 & !1, seen.1 & !1);
        let geometry = Geometry {
            seen_size: [seen.0 as i32, seen.1 as i32],
            scale: [seen.0 as f32 / target.0 as f32, seen.1 as f32 / target.1 as f32],
            texel: [1.0 / surface.0 as f32, 1.0 / surface.1 as f32],
            turns: rotation as u32,
            unused: 0,
        };

        let output = output_texture(gpu, target)?;
        let pass = |code: &[u8],
                    source: Option<&ID3D11Texture2D>,
                    target: &ID3D11Texture2D,
                    format,
                    size: (u32, u32)| {
            let (mut shader, mut from, mut into) = (None, None, None);
            // En la salida, el formato de la vista elige el plano: R8 es la luma y R8G8 el color.
            let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: format,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
            };
            unsafe {
                device.CreatePixelShader(code, None, Some(&mut shader))?;
                device.CreateRenderTargetView(target, Some(&desc), Some(&mut into))?;
                if let Some(source) = source {
                    device.CreateShaderResourceView(source, None, Some(&mut from))?;
                }
            }
            anyhow::Ok(Pass {
                shader: shader.context(both("sin sombreador", "no shader"))?,
                source: from,
                target: into.context(both("sin vista de salida", "no output view"))?,
                viewport: D3D11_VIEWPORT {
                    Width: size.0 as f32,
                    Height: size.1 as f32,
                    MaxDepth: 1.0,
                    ..Default::default()
                },
            })
        };
        let mut passes = Vec::new();
        for (format, between, size, exactly, narrow, scaled) in [
            (
                DXGI_FORMAT_R8_UNORM,
                DXGI_FORMAT_R16_FLOAT,
                target,
                &shaders.luma_exact,
                &shaders.luma_narrow,
                &shaders.luma_scaled,
            ),
            (
                DXGI_FORMAT_R8G8_UNORM,
                DXGI_FORMAT_R16G16_FLOAT,
                (target.0 / 2, target.1 / 2),
                &shaders.chroma_exact,
                &shaders.chroma_narrow,
                &shaders.chroma_scaled,
            ),
        ] {
            if exact {
                passes.push(pass(exactly, None, &output, format, size)?);
                continue;
            }
            // Ya del ancho que se transmite, y todavía del alto de la pantalla.
            let narrowed = (size.0, seen.1);
            let middle = render_target(gpu, narrowed, between, D3D11_BIND_SHADER_RESOURCE)?;
            passes.push(pass(narrow, None, &middle, between, narrowed)?);
            passes.push(pass(scaled, Some(&middle), &output, format, size)?);
        }

        let (mut vertex, mut constants, mut sampler) = (None, None, None);
        unsafe {
            device.CreateVertexShader(&shaders.vertex, None, Some(&mut vertex))?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<Geometry>() as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA { pSysMem: (&raw const geometry).cast(), ..Default::default() }),
                Some(&mut constants),
            )?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: D3D11_FLOAT32_MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
        }
        Ok(Self {
            vertex: vertex.context(both("sin sombreador de vértices", "no vertex shader"))?,
            passes,
            geometry: constants.context(both("sin constantes", "no constants"))?,
            sampler: sampler.context(both("sin muestreador", "no sampler"))?,
            output,
        })
    }

    /// Deja la imagen convertida en [`Self::output`]. Solo encola el trabajo.
    pub fn convert(&mut self, gpu: &Gpu, desktop: &ID3D11Texture2D) -> Result<()> {
        let mut view = None;
        let context = &gpu.context;
        unsafe {
            gpu.device.CreateShaderResourceView(desktop, None, Some(&mut view))?;
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.geometry.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            for pass in &self.passes {
                context.OMSetRenderTargets(Some(&[Some(pass.target.clone())]), None);
                context.PSSetShaderResources(0, Some(&[view.clone(), pass.source.clone()]));
                context.RSSetViewports(Some(&[pass.viewport]));
                context.PSSetShader(&pass.shader, None);
                context.Draw(3, 0);
            }
            // Soltar las texturas: la de entrada es de Windows y la de salida la
            // va a leer el codificador.
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None, None]));
        }
        Ok(())
    }

    pub fn output(&self) -> &ID3D11Texture2D {
        &self.output
    }
}

fn output_texture(gpu: &Gpu, size: (u32, u32)) -> Result<ID3D11Texture2D> {
    // En NVIDIA, como siempre. A las demás también se les deja leerla con sombreadores, igual que hace Chromium:
    // alguna puede necesitarlo antes de codificarla.
    let nvidia = gpu.place.vendor == NVIDIA;
    let readable = if nvidia { Default::default() } else { D3D11_BIND_SHADER_RESOURCE };
    render_target(gpu, size, DXGI_FORMAT_NV12, readable)
}

fn render_target(
    gpu: &Gpu,
    (width, height): (u32, u32),
    format: DXGI_FORMAT,
    also: D3D11_BIND_FLAG,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET | also).0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.with_context(|| {
        both(
            format!("no se pudo crear la imagen de {width}x{height}"),
            format!("couldn't create the {width}x{height} image"),
        )
    })?;
    texture.context(both("D3D11 no devolvió la textura", "D3D11 didn't return the texture"))
}

struct Shaders {
    vertex: Vec<u8>,
    luma_exact: Vec<u8>,
    chroma_exact: Vec<u8>,
    luma_narrow: Vec<u8>,
    luma_scaled: Vec<u8>,
    chroma_narrow: Vec<u8>,
    chroma_scaled: Vec<u8>,
}

impl Shaders {
    /// Se compilan una vez por proceso.
    fn get() -> Result<&'static Self> {
        static SHADERS: OnceLock<Result<Shaders, Both>> = OnceLock::new();
        let compiled = SHADERS.get_or_init(|| {
            let shaders = || -> Result<Self> {
                Ok(Self {
                    vertex: compile(c"cover_vs", c"vs_5_0")?,
                    luma_exact: compile(c"luma_exact_ps", c"ps_5_0")?,
                    chroma_exact: compile(c"chroma_exact_ps", c"ps_5_0")?,
                    luma_narrow: compile(c"luma_narrow_ps", c"ps_5_0")?,
                    luma_scaled: compile(c"luma_scaled_ps", c"ps_5_0")?,
                    chroma_narrow: compile(c"chroma_narrow_ps", c"ps_5_0")?,
                    chroma_scaled: compile(c"chroma_scaled_ps", c"ps_5_0")?,
                })
            };
            shaders().map_err(|error| explain(&error))
        });
        compiled.as_ref().map_err(|error| anyhow!(error.clone()))
    }
}

fn compile(entry: &CStr, target: &CStr) -> Result<Vec<u8>> {
    let source = include_str!("convert.hlsl");
    let (mut code, mut errors) = (None, None);
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        let detail = errors.as_ref().map(|blob| String::from_utf8_lossy(bytes(blob)).into_owned());
        let detail = detail.unwrap_or_else(|| error.code().to_string());
        bail!(both(
            format!("{entry:?} no compila: {detail}"),
            format!("{entry:?} doesn't compile: {detail}")
        ));
    }
    Ok(bytes(&code.context(both("sin código compilado", "no compiled code"))?).to_vec())
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

/// Compila los sombreadores por adelantado, para no hacerlo al conectar.
pub fn warm_up() -> Result<()> {
    Shaders::get().map(|_| ())
}
