//! Los codificadores que da Windows, por Media Foundation: el de la tarjeta, sea de la marca que sea, y el
//! suyo, que trabaja en el procesador.
//!
//! La baja latencia hay que pedirla antes de fijar los formatos. Después también contesta que sí, pero no
//! hace nada: el de Windows retiene entonces un cuadro por hilo, unos 300 ms.

use super::encoder::{
    clamp_bitrate, min_qp, threads, Encoded, EncoderConfig, Frame, Hung, MissingComponent, VideoEncoder,
    FIRST_PATIENCE, PATIENCE,
};
use super::gpu::Gpu;
use super::rate::Rate;
use super::screens::{INTEL, NVIDIA};
use anyhow::{anyhow, bail, Context, Result};
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use mirror_proto::ipc::RateMode;
use mirror_proto::language::{both, Both};
use mirror_proto::session::Codec;
use mirror_proto::Language;
use parking_lot::Mutex;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{implement, w, IUnknownImpl, Interface, Ref, GUID, HRESULT, PWSTR};
use windows::Win32::Foundation::{E_NOTIMPL, LUID};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoIncrementMTAUsage, CoTaskMemFree, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Variant::VARIANT;

/// «H264 Encoder MFT», el que trae Windows.
const WINDOWS_H264: GUID = GUID::from_u128(0x6ca50344_051a_4ded_9779_a43305165e35);
/// Más hilos solo gastan más: por encima de ocho no va más rápido.
const MAX_THREADS: usize = 8;
/// Media Foundation cuenta el tiempo en décimas de microsegundo.
const SECOND: i64 = 10_000_000;
/// Bits por píxel que caben en lo que reservan los controladores de AMD: por encima se desbordan.
const AMD_BITS_PER_PIXEL: u64 = 3;

/// Un codificador de Media Foundation.
pub struct Platform {
    // El orden importa al destruir: su dueño lo cierra antes de que se suelte.
    input: Input,
    transform: IMFTransform,
    api: ICodecAPI,
    config: EncoderConfig,
    /// Si la tasa la reparte Slipcast.
    rate: Option<Rate>,
    /// Dónde deja los cuadros, si no los trae él.
    output: Option<IMFSample>,
    count: i64,
    /// Cuándo se codificó el último.
    last: Instant,
    /// Cuadros seguidos que casi no ocuparon.
    calm: u32,
    name: String,
    refused: Vec<Both>,
}

enum Input {
    /// El de la tarjeta lee la textura donde está, y avisa de lo que hace por eventos.
    Card {
        _owner: Owner,
        events: Receiver<Event>,
        /// Cuadros que ha pedido y no se le han dado.
        needs: u32,
        context: ID3D11DeviceContext,
        texture: ID3D11Texture2D,
    },
    /// Al de Windows hay que bajarle la imagen.
    Memory(Reader),
}

/// Qué pasó y si fue bien.
type Event = (i32, HRESULT);

/// Quien creó el codificador de la tarjeta es quien tiene que cerrarlo.
struct Owner(IMFActivate);

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = unsafe { self.0.ShutdownObject() };
    }
}

impl Platform {
    /// El de la tarjeta en la que está `gpu`.
    pub fn vendor(gpu: &Gpu, input: &ID3D11Texture2D, config: EncoderConfig, rate: RateMode) -> Result<Self> {
        start_up()?;
        let owner = Owner(find(config.codec, gpu.place.luid)?);
        let name = text(&owner.0, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default();
        unsafe {
            let transform: IMFTransform = owner
                .0
                .ActivateObject()
                .context(both("el codificador no se activa", "the encoder won't start"))?;
            transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            // Sus hilos usan el mismo dispositivo que este.
            let _ = gpu.context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.context(both("sin gestor de dispositivo", "no device manager"))?;
            manager.ResetDevice(&gpu.device, token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize).context(
                both("el codificador no acepta la tarjeta", "the encoder doesn't accept the graphics card"),
            )?;
            let (tell, events) = unbounded();
            let (context, texture) = (gpu.context.clone(), input.clone());
            let source = Input::Card { _owner: owner, events, needs: 0, context, texture };
            let platform = Self::start(gpu, transform, source, config, rate, name)?;
            let generator: IMFMediaEventGenerator = platform.transform.cast()?;
            let listener: IMFAsyncCallback = Listener { generator: generator.clone(), tell }.into();
            generator.BeginGetEvent(&listener, None)?;
            platform.begin()
        }
    }

    /// El de Windows, en el procesador.
    pub fn windows(
        gpu: &Gpu,
        input: &ID3D11Texture2D,
        config: EncoderConfig,
        rate: RateMode,
    ) -> Result<Self> {
        start_up()?;
        let transform = unsafe { CoCreateInstance(&WINDOWS_H264, None, CLSCTX_INPROC_SERVER) }
            .context(both("Windows no trae su codificador", "Windows doesn't have its own encoder"))?;
        let source = Input::Memory(Reader::new(gpu, input)?);
        Self::start(gpu, transform, source, config, rate, "H264 Encoder MFT".into())?.begin()
    }

    /// Le pone los ajustes y los formatos, en el orden que hace falta.
    fn start(
        gpu: &Gpu,
        transform: IMFTransform,
        input: Input,
        config: EncoderConfig,
        rate: RateMode,
        name: String,
    ) -> Result<Self> {
        let api: ICodecAPI = transform
            .cast()
            .context(both("el codificador no se deja ajustar", "the encoder can't be configured"))?;
        let pixels = config.width * config.height;
        let floor = min_qp(config.codec);
        let rate = (rate == RateMode::Own).then(|| Rate::new(config.bitrate_bps, config.fps, pixels, floor));
        let mut platform = Self {
            input,
            transform,
            api,
            config,
            rate,
            output: None,
            count: 0,
            last: Instant::now(),
            calm: 0,
            name,
            refused: Vec::new(),
        };
        platform.tune(gpu.place.vendor)?;
        platform.set_formats()?;
        Ok(platform)
    }

    fn tune(&mut self, vendor: u32) -> Result<()> {
        let config = self.config;
        self.ask(both("baja latencia", "low latency"), &CODECAPI_AVLowLatencyMode, true);
        let mode = match self.rate {
            Some(_) => eAVEncCommonRateControlMode_Quality,
            None => eAVEncCommonRateControlMode_CBR,
        };
        // Es lo único imprescindible: sin esto la tasa sería cualquiera.
        self.set(&CODECAPI_AVEncCommonRateControlMode, mode.0 as u32)
            .context(both("no acepta el reparto de la tasa", "it doesn't accept the bitrate mode"))?;
        if let Some(rate) = &mut self.rate {
            let first = rate.choose(1.0, true, Duration::ZERO);
            self.ask(both("QP", "QP"), &CODECAPI_AVEncVideoEncodeQP, first as u64);
        } else {
            self.ask(both("tasa", "bitrate"), &CODECAPI_AVEncCommonMeanBitRate, self.mean_bitrate());
            self.ask(both("reserva", "buffer"), &CODECAPI_AVEncCommonBufferSize, self.bucket());
            self.ask(both("QP mínimo", "minimum QP"), &CODECAPI_AVEncVideoMinQP, min_qp(config.codec));
        }
        self.ask(both("claves periódicas", "periodic keyframes"), &CODECAPI_AVEncMPVGOPSize, u32::MAX);
        self.ask(both("cuadros B", "B-frames"), &CODECAPI_AVEncMPVDefaultBPictureCount, 0u32);
        if config.codec == Codec::H264 {
            self.ask(both("CABAC", "CABAC"), &CODECAPI_AVEncH264CABACEnable, true);
        }
        match self.input {
            Input::Card { .. } => {
                // Compartir la pantalla. En NVIDIA baja de 2,2 a 1,5 ms; en AMD no se sabe qué hace.
                if matches!(vendor, NVIDIA | INTEL) {
                    let remote = eAVScenarioInfo_DisplayRemoting.0 as u32;
                    self.ask(both("pantalla remota", "remote display"), &CODECAPI_AVScenarioInfo, remote);
                }
                // Los de Intel lo exigen aunque sea una sola.
                if vendor == INTEL {
                    self.ask(both("capas", "layers"), &CODECAPI_AVEncVideoTemporalLayerCount, 1u32);
                }
            }
            Input::Memory(_) => {
                let threads = (threads() / 2).clamp(2, MAX_THREADS) as u32;
                self.ask(both("hilos", "threads"), &CODECAPI_AVEncNumWorkerThreads, threads);
            }
        }
        Ok(())
    }

    fn set_formats(&mut self) -> Result<()> {
        let EncoderConfig { codec, width, height, fps, .. } = self.config;
        let describe = |subtype: &GUID| -> windows::core::Result<IMFMediaType> {
            unsafe {
                let media = MFCreateMediaType()?;
                media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                media.SetUINT64(&MF_MT_FRAME_SIZE, (width as u64) << 32 | height as u64)?;
                media.SetUINT64(&MF_MT_FRAME_RATE, (fps as u64) << 32 | 1)?;
                media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
                media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(media)
            }
        };
        let profile = match codec {
            Codec::H264 => eAVEncH264VProfile_High.0,
            Codec::Hevc => eAVEncH265VProfile_Main_420_8.0,
        };
        unsafe {
            let output = describe(&subtype(codec))?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, self.mean_bitrate())?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
            let what = || {
                both(
                    format!("no codifica {codec:?} de {width}x{height} a {fps}"),
                    format!("it doesn't encode {codec:?} at {width}x{height} and {fps} fps"),
                )
            };
            self.transform.SetOutputType(0, &output, 0).with_context(what)?;
            self.transform.SetInputType(0, &describe(&MFVideoFormat_NV12)?, 0).with_context(what)?;
            let info = self.transform.GetOutputStreamInfo(0)?;
            let brings = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
            if info.dwFlags & brings as u32 == 0 {
                // Un cuadro codificado nunca ocupa más que la imagen sin comprimir.
                let raw = width * height * 3 / 2;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(raw))?)?;
                self.output = Some(sample);
            }
        }
        Ok(())
    }

    fn begin(self) -> Result<Self> {
        unsafe {
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        Ok(self)
    }

    fn set(&self, key: &GUID, value: impl Into<VARIANT>) -> windows::core::Result<()> {
        unsafe { self.api.SetValue(key, &value.into()) }
    }

    /// Un ajuste que cada marca admite o no.
    fn ask(&mut self, name: Both, key: &GUID, value: impl Into<VARIANT>) {
        if self.set(key, value).is_err() {
            self.refused.push(name);
        }
    }

    fn mean_bitrate(&self) -> u32 {
        let EncoderConfig { width, height, fps, bitrate_bps, .. } = self.config;
        let fits = width as u64 * height as u64 * fps as u64 * AMD_BITS_PER_PIXEL;
        fits.min(bitrate_bps as u64) as u32
    }

    /// En bytes. Dos cuadros: con uno, el de NVIDIA no hace caso.
    fn bucket(&self) -> u32 {
        self.mean_bitrate() / 8 / self.config.fps * 2
    }

    /// La imagen de este momento, como la quiere el codificador.
    fn sample(&mut self) -> Result<IMFSample> {
        let (width, height) = (self.config.width as usize, self.config.height as usize);
        unsafe {
            let sample = MFCreateSample()?;
            match &mut self.input {
                Input::Card { context, texture, .. } => {
                    let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &*texture, 0, false)?;
                    buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
                    sample.AddBuffer(&buffer)?;
                    // La conversión tiene que haber salido ya hacia la tarjeta: el codificador no la espera.
                    context.Flush();
                }
                Input::Memory(reader) => {
                    let size = width * height * 3 / 2;
                    let buffer = MFCreateMemoryBuffer(size as u32)?;
                    let mut data = std::ptr::null_mut();
                    buffer.Lock(&mut data, None, None)?;
                    let packed = std::slice::from_raw_parts_mut(data, size);
                    let read = reader.read(|rows| {
                        rows.zip(packed.chunks_exact_mut(width))
                            .for_each(|(row, packed)| packed.copy_from_slice(row));
                    });
                    buffer.Unlock()?;
                    read?;
                    buffer.SetCurrentLength(size as u32)?;
                    sample.AddBuffer(&buffer)?;
                }
            }
            Ok(sample)
        }
    }

    /// Le da un cuadro y espera a que salga.
    fn pass(&mut self, sample: &IMFSample, until: Instant) -> Result<Vec<u8>> {
        let enter = |transform: &IMFTransform| {
            unsafe { transform.ProcessInput(0, sample, 0) }
                .context(both("el codificador no acepta el cuadro", "the encoder doesn't accept the frame"))
        };
        if let Input::Memory(_) = self.input {
            enter(&self.transform)?;
            // Si lo primero que cuenta es que cambió el formato, el cuadro viene detrás.
            let data = match self.take()? {
                None => self.take()?,
                data => data,
            };
            return data.context(both("el codificador retiene los cuadros", "the encoder holds frames back"));
        }
        while !self.ready_for_more() {
            self.wait(until)?;
        }
        enter(&self.transform)?;
        loop {
            if self.wait(until)? {
                if let Some(data) = self.take()? {
                    return Ok(data);
                }
            }
        }
    }

    fn ready_for_more(&mut self) -> bool {
        let Input::Card { needs, .. } = &mut self.input else { return true };
        let ready = *needs > 0;
        *needs = needs.saturating_sub(1);
        ready
    }

    /// Espera el próximo aviso. `true` si hay un cuadro listo.
    fn wait(&mut self, until: Instant) -> Result<bool> {
        let Input::Card { events, needs, .. } = &mut self.input else { return Ok(true) };
        let (kind, status) = events.recv_deadline(until).map_err(|error| match error {
            RecvTimeoutError::Timeout => anyhow!(Hung),
            RecvTimeoutError::Disconnected => anyhow!(both("el codificador se cerró", "the encoder closed")),
        })?;
        status.ok().context(both("el codificador avisa de un fallo", "the encoder reports a failure"))?;
        *needs += (kind == METransformNeedInput.0) as u32;
        Ok(kind == METransformHaveOutput.0)
    }

    /// Recoge el cuadro que haya. `None` si aún no hay ninguno, o si solo cambió el formato.
    fn take(&mut self) -> Result<Option<Vec<u8>>> {
        unsafe {
            let sample = ManuallyDrop::new(self.output.clone());
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER { pSample: sample, ..Default::default() }];
            let mut status = 0;
            let done = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            let sample = ManuallyDrop::take(&mut buffers[0].pSample);
            drop(ManuallyDrop::take(&mut buffers[0].pEvents));
            match done {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let media = self.transform.GetOutputAvailableType(0, 0)?;
                    self.transform.SetOutputType(0, &media, 0)?;
                    return Ok(None);
                }
                Err(error) => {
                    return Err(anyhow!(error)
                        .context(both("no se pudo recoger el cuadro", "couldn't collect the frame")))
                }
            }
            let sample = sample
                .context(both("el codificador no entregó nada", "the encoder didn't deliver anything"))?;
            // La última hora que se le puso; medio cuadro de margen, porque algunos la redondean.
            let expected = (self.count - 1) * SECOND / self.config.fps as i64;
            let late = |time| time < expected - SECOND / self.config.fps as i64 / 2;
            if sample.GetSampleTime().is_ok_and(late) {
                bail!(both("el codificador entrega cuadros atrasados", "the encoder delivers late frames"));
            }
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut size) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut size))?;
            let bytes = std::slice::from_raw_parts(data, size as usize).to_vec();
            buffer.Unlock()?;
            Ok(Some(bytes))
        }
    }

    /// Las cabeceras, cuando no van delante de cada clave.
    fn headers(&self) -> Result<Vec<u8>> {
        unsafe {
            let media = self.transform.GetOutputCurrentType(0)?;
            let size = media
                .GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)
                .context(both("faltan las cabeceras del video", "the video headers are missing"))?;
            let mut headers = vec![0; size as usize];
            media.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut headers, None)?;
            Ok(headers)
        }
    }

    /// Codifica lo que haya en la textura. Devuelve los bytes, si salió una clave y con qué QP se pidió.
    fn attempt(
        &mut self,
        changed: f32,
        keyframe: bool,
        since: Duration,
    ) -> Result<(Vec<u8>, bool, Option<u32>)> {
        let first = self.count == 0;
        let sample = self.sample()?;
        let interval = SECOND / self.config.fps as i64;
        unsafe {
            sample.SetSampleTime(self.count * SECOND / self.config.fps as i64)?;
            sample.SetSampleDuration(interval)?;
        }
        // El primero lo es sin pedirlo.
        if keyframe && !first {
            self.set(&CODECAPI_AVEncVideoForceKeyFrame, 1u32)
                .context(both("no acepta que se le pida una clave", "it doesn't accept keyframe requests"))?;
        }
        let asked = self.rate.as_mut().map(|rate| rate.choose(changed, keyframe, since));
        if let Some(qp) = asked {
            // Unos atienden a lo primero y otros a lo segundo.
            let _ = self.set(&CODECAPI_AVEncVideoEncodeQP, qp as u64);
            unsafe { sample.SetUINT64(&MFSampleExtension_VideoEncodeQP, qp as u64) }?;
        }
        self.count += 1;
        let until = Instant::now() + if first { FIRST_PATIENCE } else { PATIENCE };
        let data = self.pass(&sample, until)?;

        let (mut data, contents) = tidy(self.config.codec, data);
        if data.is_empty() {
            bail!(both("el codificador devolvió un cuadro vacío", "the encoder returned an empty frame"));
        }
        if keyframe && !contents.keyframe {
            bail!(both(
                "el codificador no da la clave que se le pide",
                "the encoder doesn't give the keyframe it's asked for"
            ));
        }
        if contents.keyframe && !contents.headers {
            data.splice(..0, self.headers()?);
        }
        Ok((data, contents.keyframe, asked))
    }
}

impl VideoEncoder for Platform {
    fn encode(&mut self, frame: Frame) -> Result<Encoded> {
        let since = std::mem::replace(&mut self.last, Instant::now()).elapsed();
        let (mut data, mut keyframe, mut asked) =
            self.attempt(frame.changed, frame.keyframe || self.count == 0, since)?;
        if let (Some(rate), Some(qp), false) = (&self.rate, asked, keyframe) {
            if rate.missed(data.len(), qp) {
                // Quien mira no lo recibe, así que nada puede apoyarse en él.
                (data, keyframe, asked) = self.attempt(1.0, true, Duration::ZERO)?;
            }
        }
        if let (Some(rate), Some(qp)) = (&mut self.rate, asked) {
            rate.spent(data.len(), qp, keyframe);
        }
        let share = self.config.bitrate_bps / 8 / self.config.fps;
        self.calm = if data.len() as u32 <= share / 20 { self.calm + 1 } else { 0 };
        let sharp = asked.map_or(self.calm >= 2, |qp| qp <= min_qp(self.config.codec) + 1);
        Ok(Encoded { data, keyframe, qp: asked.unwrap_or(0), sharp })
    }

    fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<()> {
        self.config.bitrate_bps = clamp_bitrate(bitrate_bps);
        if let Some(rate) = &mut self.rate {
            rate.set_bitrate(self.config.bitrate_bps);
            return Ok(());
        }
        self.set(&CODECAPI_AVEncCommonMeanBitRate, self.mean_bitrate())
            .context(both("no acepta otra tasa", "it doesn't accept another bitrate"))?;
        let _ = self.set(&CODECAPI_AVEncCommonBufferSize, self.bucket());
        Ok(())
    }

    /// Los de Media Foundation solo conservan el último: sin él hace falta una clave.
    fn invalidate(&mut self, _first: u64) -> Result<bool> {
        Ok(false)
    }

    fn describe(&self) -> Both {
        let name = &self.name;
        if self.refused.is_empty() {
            return both(name.clone(), name.clone());
        }
        let refused = |language| {
            self.refused.iter().map(|setting| setting.text(language)).collect::<Vec<_>>().join(", ")
        };
        both(
            format!("{name}, que no deja ajustar: {}", refused(Language::Es)),
            format!("{name}, which doesn't allow setting: {}", refused(Language::En)),
        )
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        unsafe {
            for message in [
                MFT_MESSAGE_NOTIFY_END_OF_STREAM,
                MFT_MESSAGE_COMMAND_FLUSH,
                MFT_MESSAGE_NOTIFY_END_STREAMING,
            ] {
                let _ = self.transform.ProcessMessage(message, 0);
            }
        }
    }
}

/// Pasa los avisos del codificador, que llegan en hilos de Windows, a quien lo usa.
#[implement(IMFAsyncCallback)]
struct Listener {
    generator: IMFMediaEventGenerator,
    tell: Sender<Event>,
}

impl IMFAsyncCallback_Impl for Listener_Impl {
    fn GetParameters(&self, _flags: *mut u32, _queue: *mut u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        unsafe {
            let event = self.generator.EndGetEvent(result.ok()?)?;
            if self.tell.send((event.GetType()? as i32, event.GetStatus()?)).is_ok() {
                self.generator.BeginGetEvent(&self.to_interface::<IMFAsyncCallback>(), None)?;
            }
        }
        Ok(())
    }
}

/// Carga Media Foundation, una vez por proceso. El programa arranca sin ella (ver `build.rs`): si faltara y se
/// llamase a algo suyo sin comprobarlo antes, Windows lo cerraría.
fn start_up() -> Result<()> {
    static STARTED: Mutex<bool> = Mutex::new(false);
    let mut started = STARTED.lock();
    if !*started {
        unsafe {
            LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| MissingComponent)?;
            // Así la puede usar cualquier hilo, aunque el que la estrenó ya haya terminado.
            CoIncrementMTAUsage()?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE)
                .context(both("Media Foundation no arranca", "Media Foundation doesn't start"))?;
        }
        *started = true;
    }
    Ok(())
}

/// El mejor codificador de esa tarjeta.
fn find(codec: Codec, luid: LUID) -> Result<IMFActivate> {
    enumerate(codec, Some(luid))?.into_iter().next().with_context(|| {
        // Si Windows sí conoce alguno, el fallo está en a quién se lo atribuye.
        let others = enumerate(codec, None).unwrap_or_default();
        let names: Vec<String> =
            others.iter().filter_map(|other| text(other, &MFT_FRIENDLY_NAME_Attribute)).collect();
        let names = names.join(", ");
        both(
            format!("esta tarjeta no ofrece codificador de {codec:?} (en este PC hay: {names})"),
            format!("this graphics card has no {codec:?} encoder (this PC has: {names})"),
        )
    })
}

/// Los codificadores de las tarjetas de este PC, o solo los de una.
fn enumerate(codec: Codec, luid: Option<LUID>) -> Result<Vec<IMFActivate>> {
    let kind = |subtype| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
    let (input, output) = (kind(MFVideoFormat_NV12), kind(subtype(codec)));
    let (mut list, mut count, mut attributes) = (std::ptr::null_mut(), 0, None);
    unsafe {
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.context(both("sin atributos", "no attributes"))?;
        if let Some(luid) = luid {
            let bytes = std::slice::from_raw_parts((&raw const luid).cast::<u8>(), size_of::<LUID>());
            attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, bytes)?;
        }
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &attributes,
            &mut list,
            &mut count,
        )
        .context(both(
            "Windows no dice qué codificadores hay",
            "Windows doesn't say which encoders there are",
        ))?;
        let found = (0..count as usize).filter_map(|at| list.add(at).read()).collect();
        CoTaskMemFree(Some(list.cast_const().cast()));
        Ok(found)
    }
}

fn text(activate: &IMFActivate, key: &GUID) -> Option<String> {
    let (mut value, mut size) = (PWSTR::null(), 0);
    unsafe {
        activate.GetAllocatedString(key, &mut value, &mut size).ok()?;
        let text = String::from_utf16_lossy(value.as_wide());
        CoTaskMemFree(Some(value.0.cast()));
        Some(text)
    }
}

fn subtype(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
    }
}

/// Baja a memoria una textura NV12.
struct Reader {
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    width: usize,
    height: usize,
}

impl Reader {
    fn new(gpu: &Gpu, texture: &ID3D11Texture2D) -> Result<Self> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)) }?;
        Ok(Self {
            context: gpu.context.clone(),
            texture: texture.clone(),
            staging: staging
                .context(both("D3D11 no devolvió la textura", "D3D11 didn't return the texture"))?,
            width: desc.Width as usize,
            height: desc.Height as usize,
        })
    }

    /// `f` recibe las filas: primero las de luma y después las de color.
    fn read(&self, f: impl FnOnce(&mut dyn Iterator<Item = &[u8]>)) -> Result<()> {
        unsafe {
            self.context.CopyResource(&self.staging, &self.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pitch = map.RowPitch as usize;
            let all = std::slice::from_raw_parts(map.pData.cast::<u8>(), pitch * self.height * 3 / 2);
            f(&mut all.chunks_exact(pitch).map(|row| &row[..self.width]));
            self.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Contents {
    /// Un decodificador puede empezar aquí.
    keyframe: bool,
    headers: bool,
}

/// Mira qué trae un cuadro y le quita el relleno con el que algunos cumplen la tasa: en la red solo estorba.
fn tidy(codec: Codec, data: Vec<u8>) -> (Vec<u8>, Contents) {
    let kind = |first: u8| match codec {
        Codec::H264 => first & 31,
        Codec::Hevc => first >> 1 & 63,
    };
    let (mut contents, mut filler) = (Contents::default(), Vec::new());
    let mut starts = starts(&data).peekable();
    while let Some(start) = starts.next() {
        // El cero que alarga algunos prefijos es de la unidad que viene.
        let end = starts.peek().map_or(data.len(), |next| next - (data[next - 1] == 0) as usize);
        let kind = data.get(start + 3).map_or(0, |first| kind(*first));
        match (codec, kind) {
            (Codec::H264, 5) | (Codec::Hevc, 19 | 20) => contents.keyframe = true,
            (Codec::H264, 7) | (Codec::Hevc, 33) => contents.headers = true,
            (Codec::H264, 12) | (Codec::Hevc, 38) => {
                filler.push(start - (start > 0 && data[start - 1] == 0) as usize..end);
            }
            _ => {}
        }
    }
    drop(starts);
    let mut data = data;
    for range in filler.into_iter().rev() {
        data.drain(range);
    }
    (data, contents)
}

/// Dónde está cada prefijo `00 00 01`.
fn starts(data: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(&[first, second, third]) = data.get(at..at + 3) {
            let found = (first, second, third) == (0, 0, 1);
            let from = at;
            // Tras un byte mayor que 1 no puede haber prefijo hasta pasarlo entero.
            at += if third > 0 { 3 } else { 1 };
            if found {
                return Some(from);
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_relleno_se_quita_y_lo_demas_queda_igual() {
        let picture = [0, 0, 0, 1, 0x67, 9, 9, 0, 0, 1, 0x68, 8, 0, 0, 1, 0x65, 7, 0, 0, 3, 7];
        let filler = [0, 0, 0, 1, 0x0C, 0xFF, 0xFF, 0xFF, 0x80];
        let mut data = picture.to_vec();
        data.extend(filler);
        data.extend([0, 0, 1, 0x0C, 0xFF, 0x80]);
        let keyframe = Contents { keyframe: true, headers: true };
        assert_eq!(tidy(Codec::H264, data), (picture.to_vec(), keyframe));

        // También en medio, y sin comerse el cero del prefijo siguiente.
        let slice = [0, 0, 0, 1, 0x41, 1, 2, 3];
        let data = [&slice[..], &filler, &slice].concat();
        assert_eq!(tidy(Codec::H264, data), ([slice, slice].concat(), Contents::default()));

        // En HEVC los números son otros: VPS, SPS, PPS e IDR.
        let hevc =
            [[0, 0, 1, 32 << 1, 1], [0, 0, 1, 33 << 1, 1], [0, 0, 1, 34 << 1, 1], [0, 0, 1, 19 << 1, 1]];
        let data = [&hevc.concat()[..], &[0, 0, 1, 38 << 1, 1, 0xFF, 0x80]].concat();
        assert_eq!(tidy(Codec::Hevc, data), (hevc.concat(), keyframe));
    }

    #[test]
    fn cualquier_basura_se_puede_mirar() {
        for junk in
            [&[][..], &[0], &[0, 0], &[0, 0, 1], &[0, 0, 0, 1], &[0, 0, 1, 0, 0, 1], &[1, 0, 0, 1, 12]]
        {
            for codec in [Codec::H264, Codec::Hevc] {
                let (data, _) = tidy(codec, junk.to_vec());
                assert!(data.len() <= junk.len());
            }
        }
    }
}
