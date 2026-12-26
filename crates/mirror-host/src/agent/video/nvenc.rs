//! Codificación por hardware con NVENC.
//!
//! Ajustes elegidos midiendo en una RTX 5060 Ti a 1080p con texto real:
//! - H.264 usa P2: tarda lo mismo que P1 (1,7 ms) y P1 se hunde con texturas que
//!   se desplazan (QP 43 frente a 18). P4 añade más de 1 ms y mejora menos de
//!   0,5 dB.
//! - HEVC usa P1: 1,5 ms y mejor imagen que H.264 con P4.
//! - El modo asíncrono no es más rápido que el síncrono.

use super::encoder::{clamp_bitrate, min_qp, Encoded, EncoderConfig, Frame, VideoEncoder};
use super::gpu::Gpu;
use anyhow::{bail, Context, Result};
use mini_nvcodec::guids::*;
use mini_nvcodec::nvenc_sys::*;
use mini_nvcodec::{try_init_nvenc, NvencApi, NvencApiVersion, NvencStatusCode};
use mirror_proto::language::{both, Both};
use mirror_proto::session::{Codec, Quality};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

/// Cuadros que se conservan para poder apoyarse en uno anterior a una pérdida. Es el
/// máximo de ambos códecs: a 60 por segundo, el aviso puede tardar unos 250 ms.
const REFERENCES: usize = 16;
/// Por encima de estos píxeles (algo más que 4K) ningún nivel de los códecs admite tantas.
const REFERENCES_PIXELS: u32 = 4096 * 2176;
const REFERENCES_HUGE: usize = 5;

/// Una sesión de NVENC.
pub struct Encoder {
    session: Session,
    config: EncoderConfig,
    settings: Box<NV_ENC_CONFIG>,
    init: NV_ENC_INITIALIZE_PARAMS,
    input: NV_ENC_REGISTERED_PTR,
    output: NV_ENC_OUTPUT_PTR,
    references: References,
    // NVENC no retiene lo que usa: tienen que sobrevivir a la sesión.
    _texture: ID3D11Texture2D,
    _device: ID3D11Device,
}

impl Encoder {
    pub fn new(gpu: &Gpu, input: &ID3D11Texture2D, config: EncoderConfig) -> Result<Self> {
        let session = Session::open(&gpu.device)?;
        let codec = match config.codec {
            Codec::H264 => NV_ENC_CODEC_H264_GUID,
            Codec::Hevc => NV_ENC_CODEC_HEVC_GUID,
        };
        let (preset, passes) = match (config.quality, config.codec) {
            (Quality::Sharp, _) => (NV_ENC_PRESET_P4_GUID, NV_ENC_MULTI_PASS::TWO_PASS_FULL_RESOLUTION),
            (_, Codec::H264) => (NV_ENC_PRESET_P2_GUID, NV_ENC_MULTI_PASS::TWO_PASS_QUARTER_RESOLUTION),
            (_, Codec::Hevc) => (NV_ENC_PRESET_P1_GUID, NV_ENC_MULTI_PASS::TWO_PASS_QUARTER_RESOLUTION),
        };
        let mut settings = session.preset(codec, preset)?;
        configure(&mut settings, &config, passes);

        let version = session.version;
        let mut init: NV_ENC_INITIALIZE_PARAMS = zeroed();
        init.version = version.initialize_params_ver();
        init.encodeGUID = codec;
        init.presetGUID = preset;
        init.tuningInfo = TUNING;
        init.encodeWidth = config.width;
        init.encodeHeight = config.height;
        init.darWidth = config.width;
        init.darHeight = config.height;
        init.frameRateNum = config.fps;
        init.frameRateDen = 1;
        init.enablePTD = 1;
        init.encodeConfig = &mut *settings;
        let api = session.api;
        check("InitializeEncoder", unsafe { (api.nvEncInitializeEncoder)(session.handle, &mut init) })
            .with_context(|| {
                let EncoderConfig { codec, width, height, .. } = config;
                both(format!("{codec:?} de {width}x{height}"), format!("{codec:?} at {width}x{height}"))
            })?;

        // Desde aquí, si algo falla `drop` libera lo que ya se haya creado.
        let mut encoder = Self {
            session,
            config,
            settings,
            init,
            input: null_mut(),
            output: null_mut(),
            references: References::new(references(&config)),
            _texture: input.clone(),
            _device: gpu.device.clone(),
        };
        encoder.register(input)?;
        Ok(encoder)
    }

    fn register(&mut self, input: &ID3D11Texture2D) -> Result<()> {
        let &Session { api, version, handle } = &self.session;
        let mut buffer: NV_ENC_CREATE_BITSTREAM_BUFFER = zeroed();
        buffer.version = version.create_bitstream_buffer_ver();
        check("CreateBitstreamBuffer", unsafe { (api.nvEncCreateBitstreamBuffer)(handle, &mut buffer) })?;
        self.output = buffer.bitstreamBuffer;

        let mut resource: NV_ENC_REGISTER_RESOURCE = zeroed();
        resource.version = version.register_resource_ver();
        resource.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::DIRECTX;
        resource.resourceToRegister = input.as_raw();
        resource.width = self.config.width;
        resource.height = self.config.height;
        resource.bufferFormat = NV_ENC_BUFFER_FORMAT::NV12;
        resource.bufferUsage = NV_ENC_BUFFER_USAGE::INPUT_IMAGE;
        check("RegisterResource", unsafe { (api.nvEncRegisterResource)(handle, &mut resource) })?;
        self.input = resource.registeredResource;
        Ok(())
    }

    fn encode_mapped(&self, map: &NV_ENC_MAP_INPUT_RESOURCE, stamp: u64, keyframe: bool) -> Result<Encoded> {
        let &Session { api, version, handle } = &self.session;
        let mut picture: NV_ENC_PIC_PARAMS = zeroed();
        picture.version = version.pic_params_ver();
        picture.inputWidth = self.config.width;
        picture.inputHeight = self.config.height;
        picture.inputTimeStamp = stamp;
        picture.inputBuffer = map.mappedResource;
        picture.bufferFmt = map.mappedBufferFmt;
        picture.outputBitstream = self.output;
        picture.pictureStruct = NV_ENC_PIC_STRUCT::FRAME;
        picture.encodePicFlags = if keyframe { NV_ENC_PIC_FLAG_FORCEIDR } else { 0 };
        check("EncodePicture", unsafe { (api.nvEncEncodePicture)(handle, &mut picture) })?;

        let mut lock: NV_ENC_LOCK_BITSTREAM = zeroed();
        lock.version = version.lock_bitstream_ver();
        lock.outputBitstream = self.output;
        check("LockBitstream", unsafe { (api.nvEncLockBitstream)(handle, &mut lock) })?;
        let size = lock.bitstreamSizeInBytes as usize;
        let data = if lock.bitstreamBufferPtr.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(lock.bitstreamBufferPtr.cast::<u8>(), size) }.to_vec()
        };
        check("UnlockBitstream", unsafe { (api.nvEncUnlockBitstream)(handle, self.output) })?;
        if data.is_empty() {
            bail!(both("NVENC devolvió un cuadro vacío", "NVENC returned an empty frame"));
        }
        Ok(Encoded {
            data,
            keyframe: lock.pictureType == NV_ENC_PIC_TYPE::IDR,
            qp: lock.frameAvgQP,
            sharp: lock.frameAvgQP <= min_qp(self.config.codec) + 1,
        })
    }
}

impl VideoEncoder for Encoder {
    fn encode(&mut self, Frame { stamp, keyframe, .. }: Frame) -> Result<Encoded> {
        let &Session { api, version, handle } = &self.session;
        let mut map: NV_ENC_MAP_INPUT_RESOURCE = zeroed();
        map.version = version.map_input_resource_ver();
        map.registeredResource = self.input;
        check("MapInputResource", unsafe { (api.nvEncMapInputResource)(handle, &mut map) })?;
        let encoded = self.encode_mapped(&map, stamp, keyframe);
        let unmapped = unsafe { (api.nvEncUnmapInputResource)(handle, map.mappedResource) };
        let encoded = encoded?;
        check("UnmapInputResource", unmapped)?;
        self.references.push(stamp, encoded.keyframe);
        Ok(encoded)
    }

    fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<()> {
        let bitrate_bps = clamp_bitrate(bitrate_bps);
        if bitrate_bps == self.config.bitrate_bps {
            return Ok(());
        }
        self.config.bitrate_bps = bitrate_bps;
        set_rate(&mut self.settings.rcParams, &self.config);
        let &Session { api, version, handle } = &self.session;
        let mut change: NV_ENC_RECONFIGURE_PARAMS = zeroed();
        change.version = version.reconfigure_params_ver();
        change.reInitEncodeParams = self.init;
        change.reInitEncodeParams.encodeConfig = &mut *self.settings;
        check("ReconfigureEncoder", unsafe { (api.nvEncReconfigureEncoder)(handle, &mut change) })
    }

    fn invalidate(&mut self, first: u64) -> Result<bool> {
        let &Session { api, handle, .. } = &self.session;
        let lost = self.references.invalidate(first);
        if !self.references.any_valid() {
            return Ok(false);
        }
        for stamp in lost {
            check("InvalidateRefFrames", unsafe { (api.nvEncInvalidateRefFrames)(handle, stamp) })?;
        }
        Ok(true)
    }

    fn describe(&self) -> Both {
        both("NVENC", "NVENC")
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let &Session { api, handle, .. } = &self.session;
        unsafe {
            if !self.input.is_null() {
                (api.nvEncUnregisterResource)(handle, self.input);
            }
            if !self.output.is_null() {
                (api.nvEncDestroyBitstreamBuffer)(handle, self.output);
            }
        }
    }
}

const TUNING: NV_ENC_TUNING_INFO = NV_ENC_TUNING_INFO::ULTRA_LOW_LATENCY;

fn references(config: &EncoderConfig) -> usize {
    if config.width.saturating_mul(config.height) <= REFERENCES_PIXELS {
        REFERENCES
    } else {
        REFERENCES_HUGE
    }
}

fn configure(settings: &mut NV_ENC_CONFIG, config: &EncoderConfig, passes: NV_ENC_MULTI_PASS) {
    settings.gopLength = NVENC_INFINITE_GOPLENGTH;
    settings.frameIntervalP = 1;
    let rate = &mut settings.rcParams;
    rate.rateControlMode = NV_ENC_PARAMS_RC_MODE::CBR;
    rate.multiPass = passes;
    rate.lowDelayKeyFrameScale = 1;
    rate.set_zeroReorderDelay(1);
    rate.set_enableLookahead(0);
    rate.set_enableMinQP(1);
    let qp = min_qp(config.codec);
    rate.minQP = NV_ENC_QP { qpInterP: qp, qpInterB: qp, qpIntra: qp };
    set_rate(rate, config);

    match config.codec {
        Codec::H264 => {
            settings.profileGUID = NV_ENC_H264_PROFILE_HIGH_GUID;
            let h264 = unsafe { &mut settings.encodeCodecConfig.h264Config };
            h264.idrPeriod = NVENC_INFINITE_GOPLENGTH;
            h264.set_repeatSPSPPS(1);
            h264.set_enableIntraRefresh(0);
            h264.maxNumRefFrames = references(config) as u32;
            h264.numRefL0 = NV_ENC_NUM_REF_FRAMES::REF_1;
            describe(&mut h264.h264VUIParameters);
        }
        Codec::Hevc => {
            settings.profileGUID = NV_ENC_HEVC_PROFILE_MAIN_GUID;
            let hevc = unsafe { &mut settings.encodeCodecConfig.hevcConfig };
            hevc.idrPeriod = NVENC_INFINITE_GOPLENGTH;
            hevc.set_repeatSPSPPS(1);
            hevc.set_enableIntraRefresh(0);
            hevc.maxNumRefFramesInDPB = references(config) as u32;
            hevc.numRefL0 = NV_ENC_NUM_REF_FRAMES::REF_1;
            describe(&mut hevc.hevcVUIParameters);
        }
    }
}

/// Ningún cuadro ocupa más que su parte de la tasa, ni siquiera los clave: así
/// un cambio de escena no hace cola en la red.
fn set_rate(rate: &mut NV_ENC_RC_PARAMS, config: &EncoderConfig) {
    rate.averageBitRate = config.bitrate_bps;
    rate.maxBitRate = config.bitrate_bps;
    rate.vbvBufferSize = config.bitrate_bps / config.fps;
    rate.vbvInitialDelay = rate.vbvBufferSize;
}

fn describe(vui: &mut NV_ENC_CONFIG_H264_VUI_PARAMETERS) {
    vui.videoSignalTypePresentFlag = 1;
    vui.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::UNSPECIFIED;
    vui.videoFullRangeFlag = 0;
    vui.colourDescriptionPresentFlag = 1;
    vui.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES::BT709;
    vui.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC::BT709;
    vui.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS::BT709;
    vui.chromaSampleLocationFlag = 1;
    // Declara que no hay reordenamiento: el decodificador no espera más cuadros.
    vui.bitstreamRestrictionFlag = 1;
}

struct Session {
    api: &'static NvencApi,
    version: NvencApiVersion,
    handle: *mut c_void,
}

impl Session {
    fn open(device: &ID3D11Device) -> Result<Self> {
        let api = try_init_nvenc().context(both(
            "NVENC no está disponible: revisa el controlador de NVIDIA",
            "NVENC isn't available: check the NVIDIA driver",
        ))?;
        let version = api.created_with;
        let mut open: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS = zeroed();
        open.version = version.open_encode_session_ex_params_ver();
        open.deviceType = NV_ENC_DEVICE_TYPE::DIRECTX;
        open.device = device.as_raw();
        open.apiVersion = version.nvencapi_version();
        let mut session = Self { api, version, handle: null_mut() };
        // Aunque falle puede devolver un identificador, que hay que liberar.
        check("OpenEncodeSession", unsafe {
            (api.nvEncOpenEncodeSessionEx)(&mut open, &mut session.handle)
        })?;
        Ok(session)
    }

    fn preset(&self, codec: GUID, preset: GUID) -> Result<Box<NV_ENC_CONFIG>> {
        let mut found: Box<NV_ENC_PRESET_CONFIG> = Box::new(zeroed());
        found.version = self.version.preset_config_ver();
        found.presetCfg.version = self.version.config_ver();
        check("GetEncodePresetConfig", unsafe {
            (self.api.nvEncGetEncodePresetConfigEx)(self.handle, codec, preset, TUNING, &mut *found)
        })?;
        Ok(Box::new(found.presetCfg))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.api.nvEncDestroyEncoder)(self.handle) };
        }
    }
}

/// Las estructuras de NVENC son datos planos y su contrato pide partir de cero.
fn zeroed<T: Copy>() -> T {
    unsafe { std::mem::zeroed() }
}

fn check(call: &str, status: NVENCSTATUS) -> Result<()> {
    match NvencStatusCode::from_raw(status) {
        Ok(()) => Ok(()),
        // Las GeForce limitan las sesiones simultáneas de todo el equipo. Al llegar
        // al tope, el controlador 621 contesta lo primero y otros lo segundo.
        Err(code @ (NvencStatusCode::IncompatibleClientKey | NvencStatusCode::OutOfMemory)) => {
            bail!(both(
                format!("NVENC: {call}: {code:?} (¿demasiadas sesiones de video en otros programas?)"),
                format!("NVENC: {call}: {code:?} (too many video sessions in other programs?)"),
            ))
        }
        Err(code) => bail!("NVENC: {call}: {code:?}"),
    }
}

/// Refleja qué cuadros conserva NVENC y cuáles siguen sirviendo.
#[derive(Debug)]
struct References {
    frames: VecDeque<(u64, bool)>,
    capacity: usize,
}

impl References {
    fn new(capacity: usize) -> Self {
        Self { frames: VecDeque::with_capacity(capacity), capacity }
    }

    fn push(&mut self, stamp: u64, keyframe: bool) {
        if keyframe {
            self.frames.clear();
        }
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back((stamp, true));
    }

    /// Devuelve los que dejan de servir ahora.
    fn invalidate(&mut self, first: u64) -> Vec<u64> {
        let lost = self.frames.iter_mut().filter(|(stamp, valid)| *valid && *stamp >= first);
        lost.map(|(stamp, valid)| {
            *valid = false;
            *stamp
        })
        .collect()
    }

    fn any_valid(&self) -> bool {
        self.frames.iter().any(|(_, valid)| *valid)
    }
}

#[cfg(test)]
mod tests {
    use super::super::explain;
    use super::*;
    use mirror_proto::Language;

    #[test]
    fn un_cuadro_perdido_no_vuelve_a_ser_referencia() {
        let mut references = References::new(REFERENCES);
        for stamp in 100..130 {
            references.push(stamp, stamp == 100);
        }
        assert_eq!(references.invalidate(116), (116..130).collect::<Vec<_>>());
        assert!(references.any_valid(), "de las 16 quedan 114 y 115");
        assert!(references.invalidate(116).is_empty(), "repetir el aviso no cambia nada");

        // Los inválidos siguen ocupando sitio: 114 y 115 salen antes que ellos.
        references.push(130, false);
        references.push(131, false);
        assert_eq!(references.invalidate(130), [130, 131]);
        assert!(!references.any_valid());

        references.push(132, true);
        assert!(references.any_valid());
        assert_eq!(references.invalidate(0), [132]);
    }

    /// Es el único fallo de NVENC que el usuario puede resolver: cerrando la otra
    /// aplicación que codifica video. Este texto le llega tal cual.
    #[test]
    fn el_limite_de_sesiones_se_explica() {
        for status in [NVENCSTATUS::ERR_INCOMPATIBLE_CLIENT_KEY, NVENCSTATUS::ERR_OUT_OF_MEMORY] {
            let error = explain(&check("OpenEncodeSession", status).unwrap_err());
            assert!(error.text(Language::Es).contains("demasiadas sesiones"), "{error}");
            assert!(error.text(Language::En).contains("too many video sessions"), "{error:+}");
        }
    }
}
