//! Las funciones de `dev.mirror.app.core.NativeCore`, y el camino de vuelta a su
//! `Listener`.
//!
//! Ningún pánico cruza la frontera y ninguna excepción de Java queda pendiente: todo
//! acaba en el registro y en un valor vacío, salvo en [`create`], que lo cuenta con una
//! excepción porque sin núcleo no hay nada que hacer.

use crate::contract::{CommandJson, Config, DecoderJson};
use crate::device::{self, Device};
use crate::host::{endpoint_config, Host, Platform};
use crate::upcalls::{Upcall, Upcalls};
use anyhow::{ensure, Context};
use jni::errors::ErrorPolicy;
use jni::objects::{JByteArray, JByteBuffer, JIntArray, JMethodID, JObject, JString};
use jni::refs::{Global, Reference};
use jni::signature::{MethodSignature, Primitive, ReturnType};
use jni::strings::JNIStr;
use jni::sys::{jboolean, jint, jlong, jvalue};
use jni::vm::{AttachConfig, JavaVM};
use jni::{jni_sig, jni_str, native_method, Env, NativeMethod};
use mirror_core::identity::Identity;
use mirror_core::sending::Outgoing;
use mirror_core::IdentitySeed;
use mirror_proto::session::Codec;
use mirror_proto::{report, DeviceId};
use mirror_sound::CHANNELS;
use parking_lot::Mutex;
use std::any::Any;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

/// Un aviso crea como mucho este puñado de objetos de Java, que se sueltan al terminar.
const LOCAL_REFS: usize = 8;

macro_rules! native {
    ($policy:ty, $($signature:tt)*) => {
        native_method! {
            java_type = "dev.mirror.app.core.NativeCore",
            error_policy = $policy,
            extern fn $($signature)*
        }
    };
}

/// El macro comprueba que cada función acepta lo que dice su firma, y exporta un nombre
/// que la incluye: si Kotlin declara otra cosa, no la encuentra. Que coincidan lo vigila
/// una prueba, porque si no solo se vería en el celular.
pub const METHODS: &[NativeMethod] = &[
    native!(Quiet, generate_seed() -> jbyte[]),
    native!(Quiet, device_id(seed: jbyte[]) -> JString),
    native!(Throw, create(
        config: JString, seed: jbyte[], records: JString, listener: "dev.mirror.app.core.NativeCore$Listener",
    ) -> jlong),
    native!(Quiet, destroy(handle: jlong)),
    native!(Quiet, command(handle: jlong, json: JString)),
    native!(Quiet, set_active_peer(handle: jlong, peer: JString)),
    native!(Quiet, pointer(handle: jlong, x: jint, y: jint)),
    native!(Quiet, button(handle: jlong, which: jint, down: jboolean, x: jint, y: jint)),
    native!(Quiet, wheel(handle: jlong, dx: jint, dy: jint)),
    native!(Quiet, key(handle: jlong, code: jint, down: jboolean)),
    native!(Quiet, text(handle: jlong, value: JString)),
    native!(Quiet, replay_cursor(handle: jlong)),
    native!(Quiet, set_decoders(handle: jlong, json: JString)),
    native!(Quiet, set_video_surface(handle: jlong, surface: "android.view.Surface")),
    native!(Quiet, set_audio_enabled(handle: jlong, enabled: jboolean)),
    native!(Quiet, start_capture(
        handle: jlong, peer: JString, width: jint, height: jint, fps: jint, speed: jint, codec: jint,
    ) -> "android.view.Surface"),
    native!(Quiet, stop_capture(handle: jlong)),
    native!(Quiet, start_sound(handle: jlong, peer: JString)),
    native!(Quiet, sound(handle: jlong, samples: "java.nio.ByteBuffer", frames: jint)),
    native!(Quiet, stop_sound(handle: jlong)),
    native!(Quiet, accept_file(handle: jlong, peer: JString, id: jlong, fd: jint)),
    native!(Quiet, send_file(handle: jlong, peer: JString, id: jlong, name: JString, size: jlong, fd: jint)),
    native!(Quiet, clean(report: JString, names: JString) -> JString),
];

type Result<T> = anyhow::Result<T>;
type This<'local> = JObject<'local>;

/// Anota el fallo y devuelve un valor vacío.
struct Quiet;

impl<T: Default> ErrorPolicy<T, anyhow::Error> for Quiet {
    type Captures<'local: 'method, 'method> = ();

    fn on_error<'local: 'method, 'method>(
        env: &mut Env<'local>,
        _: &mut (),
        error: anyhow::Error,
    ) -> jni::errors::Result<T> {
        env.exception_clear();
        log::error!("no se pudo atender a la app: {error:#}");
        Ok(T::default())
    }

    fn on_panic<'local: 'method, 'method>(
        env: &mut Env<'local>,
        _: &mut (),
        _: Box<dyn Any + Send>,
    ) -> jni::errors::Result<T> {
        env.exception_clear();
        log::error!("fallo interno al atender a la app");
        Ok(T::default())
    }
}

/// Lo cuenta con una `RuntimeException`.
struct Throw;

impl<T: Default> ErrorPolicy<T, anyhow::Error> for Throw {
    type Captures<'local: 'method, 'method> = ();

    fn on_error<'local: 'method, 'method>(
        env: &mut Env<'local>,
        _: &mut (),
        error: anyhow::Error,
    ) -> jni::errors::Result<T> {
        env.exception_clear();
        // Lanzar una excepción se cuenta como error, y aquí es justo lo que se quiere.
        let _ = env.throw(format!("{error:#}"));
        Ok(T::default())
    }

    fn on_panic<'local: 'method, 'method>(
        env: &mut Env<'local>,
        captures: &mut (),
        _: Box<dyn Any + Send>,
    ) -> jni::errors::Result<T> {
        Self::on_error(env, captures, anyhow::anyhow!("fallo interno del núcleo"))
    }
}

// ---------------------------------------------------------------- Los núcleos abiertos

struct Open {
    host: Arc<Host<Device>>,
    listener: JoinHandle<()>,
}

/// La app solo crea uno. Con una lista en vez de un puntero, un identificador viejo o
/// equivocado no hace nada en vez de romper el proceso.
static OPEN: Mutex<BTreeMap<jlong, Open>> = Mutex::new(BTreeMap::new());

fn host(handle: jlong) -> Result<Arc<Host<Device>>> {
    OPEN.lock().get(&handle).map(|open| open.host.clone()).context("el núcleo no está abierto")
}

fn create<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    config: JString<'local>,
    seed: JByteArray<'local>,
    records: JString<'local>,
    listener: JObject<'local>,
) -> Result<jlong> {
    device::set_up();
    let config: Config = serde_json::from_str(&config.try_to_string(env)?).context("configuración")?;
    let records = serde_json::from_str(&records.try_to_string(env)?).context("equipos guardados")?;
    let seed = seed_from(env, &seed)?;
    let java = Java::new(env, &listener)?;
    let vm = env.get_java_vm()?;

    let upcalls = Upcalls::default();
    let host = Host::start(Device, endpoint_config(config, seed.0, records), upcalls.clone())?;
    let listener =
        thread::Builder::new().name("mirror-avisos".into()).spawn(move || listen(vm, &java, &upcalls))?;
    let mut open = OPEN.lock();
    let handle = open.last_key_value().map_or(1, |(last, _)| last + 1);
    open.insert(handle, Open { host: Arc::new(host), listener });
    Ok(handle)
}

fn destroy<'local>(_: &mut Env<'local>, _: This<'local>, handle: jlong) -> Result<()> {
    let open = OPEN.lock().remove(&handle);
    let Open { host, listener } = open.context("el núcleo no está abierto")?;
    drop(host);
    if listener.thread().id() != thread::current().id() {
        let _ = listener.join();
    }
    Ok(())
}

// ---------------------------------------------------------------- De la app al núcleo

fn generate_seed<'local>(env: &mut Env<'local>, _: This<'local>) -> Result<JByteArray<'local>> {
    Ok(env.byte_array_from_slice(&Identity::generate_seed().0)?)
}

fn device_id<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    seed: JByteArray<'local>,
) -> Result<JString<'local>> {
    let id = Identity::from_seed(&seed_from(env, &seed)?).id();
    Ok(JString::from_str(env, id.to_string())?)
}

fn seed_from(env: &Env, seed: &JByteArray) -> Result<IdentitySeed> {
    let bytes = env.convert_byte_array(seed)?;
    Ok(IdentitySeed(bytes.try_into().map_err(|_| anyhow::anyhow!("la identidad no mide 32 bytes"))?))
}

fn peer_from(env: &Env, peer: &JString) -> Result<DeviceId> {
    Ok(peer.try_to_string(env)?.parse()?)
}

fn command<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    json: JString<'local>,
) -> Result<()> {
    // El error de serde puede citar el contenido, y ahí va lo que escribe el usuario.
    let command: CommandJson = serde_json::from_str(&json.try_to_string(env)?)
        .map_err(|e| anyhow::anyhow!("orden que no se entiende ({:?})", e.classify()))?;
    host(handle)?.command(command);
    Ok(())
}

fn set_active_peer<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    peer: JString<'local>,
) -> Result<()> {
    let peer = if peer.is_null() { None } else { Some(peer_from(env, &peer)?) };
    host(handle)?.set_active_peer(peer);
    Ok(())
}

fn pointer<'local>(_: &mut Env<'local>, _: This<'local>, handle: jlong, x: jint, y: jint) -> Result<()> {
    host(handle)?.pointer(x, y);
    Ok(())
}

fn button<'local>(
    _: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    button: jint,
    down: jboolean,
    x: jint,
    y: jint,
) -> Result<()> {
    host(handle)?.button(button, down, x, y);
    Ok(())
}

fn wheel<'local>(_: &mut Env<'local>, _: This<'local>, handle: jlong, dx: jint, dy: jint) -> Result<()> {
    host(handle)?.wheel(dx, dy);
    Ok(())
}

fn key<'local>(
    _: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    code: jint,
    down: jboolean,
) -> Result<()> {
    host(handle)?.key(code, down);
    Ok(())
}

fn text<'local>(env: &mut Env<'local>, _: This<'local>, handle: jlong, text: JString<'local>) -> Result<()> {
    host(handle)?.text(text.try_to_string(env)?);
    Ok(())
}

fn replay_cursor<'local>(_: &mut Env<'local>, _: This<'local>, handle: jlong) -> Result<()> {
    host(handle)?.replay_cursor();
    Ok(())
}

fn set_decoders<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    json: JString<'local>,
) -> Result<()> {
    let decoders: Vec<DecoderJson> = serde_json::from_str(&json.try_to_string(env)?)?;
    host(handle)?.set_decoders(decoders);
    Ok(())
}

fn set_video_surface<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    surface: JObject<'local>,
) -> Result<()> {
    host(handle)?.set_video_surface(device::surface_from(env, &surface));
    Ok(())
}

fn set_audio_enabled<'local>(
    _: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    enabled: jboolean,
) -> Result<()> {
    host(handle)?.set_audio_enabled(enabled);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn start_capture<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    peer: JString<'local>,
    width: jint,
    height: jint,
    fps: jint,
    speed: jint,
    codec: jint,
) -> Result<JObject<'local>> {
    let codec = u8::try_from(codec).ok().and_then(Codec::from_u8).context("códec desconocido")?;
    let surface = host(handle)?.start_capture(peer_from(env, &peer)?, (width, height, fps, speed), codec);
    Ok(match surface {
        Some(surface) => device::surface_to(env, &surface),
        None => JObject::null(),
    })
}

fn stop_capture<'local>(_: &mut Env<'local>, _: This<'local>, handle: jlong) -> Result<()> {
    host(handle)?.stop_capture();
    Ok(())
}

fn start_sound<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    peer: JString<'local>,
) -> Result<()> {
    host(handle)?.start_sound(peer_from(env, &peer)?)
}

/// `samples` es memoria directa con números de 32 bits, tal como los deja Android.
fn sound<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    samples: JByteBuffer<'local>,
    frames: jint,
) -> Result<()> {
    let size = usize::try_from(frames)? * CHANNELS * size_of::<f32>();
    ensure!(size <= env.get_direct_buffer_capacity(&samples)?, "no hay tantas muestras");
    let start = env.get_direct_buffer_address(&samples)?;
    // SAFETY: son bytes de una memoria de ese tamaño como mínimo, que vive mientras lo haga `samples`, y quien
    // la llena espera a que vuelva esta llamada.
    let bytes = unsafe { std::slice::from_raw_parts(start, size) };
    host(handle)?.sound(bytes.as_chunks().0.iter().map(|bytes| f32::from_ne_bytes(*bytes)));
    Ok(())
}

fn stop_sound<'local>(_: &mut Env<'local>, _: This<'local>, handle: jlong) -> Result<()> {
    host(handle)?.stop_sound();
    Ok(())
}

fn accept_file<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    peer: JString<'local>,
    id: jlong,
    fd: jint,
) -> Result<()> {
    // Antes que nada: pase lo que pase después, hay que cerrarlo.
    let file = device::file_from(fd)?;
    host(handle)?.accept_file(peer_from(env, &peer)?, u32::try_from(id)?, file);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn send_file<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    peer: JString<'local>,
    id: jlong,
    name: JString<'local>,
    size: jlong,
    fd: jint,
) -> Result<()> {
    // Antes que nada: pase lo que pase después, hay que cerrarlo.
    let source = device::source_from(fd)?;
    let file = Outgoing { name: name.try_to_string(env)?, size: u64::try_from(size)?, source };
    host(handle)?.send_file(peer_from(env, &peer)?, u32::try_from(id)?, file);
    Ok(())
}

/// La misma limpieza que usa el PC. Si falla no devuelve nada: un informe sin limpiar no debe salir.
fn clean<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    report: JString<'local>,
    names: JString<'local>,
) -> Result<JString<'local>> {
    let names: Vec<(String, String)> =
        serde_json::from_str(&names.try_to_string(env)?).map_err(|_| anyhow::anyhow!("nombres ilegibles"))?;
    let clean = report::clean(&report.try_to_string(env)?, &names);
    Ok(JString::from_str(env, clean)?)
}

// ---------------------------------------------------------------- Del núcleo a la app

/// Métodos de `Listener`, con su firma.
struct Callback(&'static JNIStr, MethodSignature<'static, 'static>);

const ON_EVENT: Callback = Callback(jni_str!("onEvent"), jni_sig!("(Ljava/lang/String;)V"));
const ON_CURSOR: Callback = Callback(jni_str!("onCursor"), jni_sig!("(IIZII)V"));
const ON_CURSOR_SHAPE: Callback = Callback(jni_str!("onCursorShape"), jni_sig!("(IIIII[B)V"));
const ON_REMOTE_INPUT: Callback = Callback(jni_str!("onRemoteInput"), jni_sig!("(Ljava/lang/String;)V"));
const ON_TOUCH_MOVE: Callback = Callback(jni_str!("onRemoteTouchMove"), jni_sig!("([I)V"));
const ON_CAPTURE_REFRESH: Callback = Callback(jni_str!("onCaptureRefresh"), jni_sig!("()V"));

/// El `Listener` y sus métodos, ya localizados.
struct Java {
    listener: Global<JObject<'static>>,
    event: JMethodID,
    cursor: JMethodID,
    cursor_shape: JMethodID,
    remote_input: JMethodID,
    touch_move: JMethodID,
    capture_refresh: JMethodID,
}

impl Java {
    fn new(env: &mut Env, listener: &JObject) -> Result<Self> {
        let class = env.get_object_class(listener)?;
        let mut find = |Callback(name, signature)| env.get_method_id(&class, name, signature);
        Ok(Self {
            event: find(ON_EVENT)?,
            cursor: find(ON_CURSOR)?,
            cursor_shape: find(ON_CURSOR_SHAPE)?,
            remote_input: find(ON_REMOTE_INPUT)?,
            touch_move: find(ON_TOUCH_MOVE)?,
            capture_refresh: find(ON_CAPTURE_REFRESH)?,
            listener: env.new_global_ref(listener)?,
        })
    }

    fn deliver(&self, env: &mut Env, call: Upcall) -> Result<()> {
        let int = |value: i32| jvalue { i: value };
        match call {
            Upcall::Event(event) => {
                let json = JString::from_str(env, serde_json::to_string(&event)?)?;
                self.call(env, self.event, &[jvalue { l: json.as_raw() }])
            }
            Upcall::Cursor(cursor) => {
                let (x, y) = (int(cursor.x as i32), int(cursor.y as i32));
                let visible = jvalue { z: cursor.visible };
                self.call(
                    env,
                    self.cursor,
                    &[x, y, visible, int(cursor.shape as i32), int(cursor.echo as i32)],
                )
            }
            Upcall::Shape(shape) => {
                let rgba = env.byte_array_from_slice(&shape.rgba)?;
                let sizes =
                    [shape.width, shape.height, shape.hot_x, shape.hot_y].map(|side| int(side as i32));
                let [width, height, hot_x, hot_y] = sizes;
                let rgba = jvalue { l: rgba.as_raw() };
                self.call(env, self.cursor_shape, &[int(shape.id as i32), width, height, hot_x, hot_y, rgba])
            }
            Upcall::Input(events) => {
                let json = JString::from_str(env, serde_json::to_string(&events)?)?;
                self.call(env, self.remote_input, &[jvalue { l: json.as_raw() }])
            }
            Upcall::TouchMove(touches) => {
                let packed: Vec<jint> =
                    touches.iter().flat_map(|t| [t.id as jint, t.pos.x as jint, t.pos.y as jint]).collect();
                let array = JIntArray::new(env, packed.len())?;
                array.set_region(env, 0, &packed)?;
                self.call(env, self.touch_move, &[jvalue { l: array.as_raw() }])
            }
            Upcall::CaptureRefresh => self.call(env, self.capture_refresh, &[]),
        }
    }

    fn call(&self, env: &mut Env, method: JMethodID, args: &[jvalue]) -> Result<()> {
        // SAFETY: `method` se buscó en la clase de `listener` con la firma que corresponde a
        // estos argumentos, y todos son objetos vivos hasta que vuelve la llamada.
        unsafe {
            env.call_method_unchecked(&self.listener, method, ReturnType::Primitive(Primitive::Void), args)
        }?;
        Ok(())
    }
}

/// Entrega los avisos hasta que se cierren.
fn listen(vm: JavaVM, java: &Java, upcalls: &Upcalls) {
    // Por aquí pasan el cursor del PC y lo que él toca en este celular.
    Device.prioritize();
    let config = || AttachConfig::new().thread_name(jni_str!("mirror-avisos"));
    let ended = vm.attach_current_thread_with_config(config, None, |env| -> Result<()> {
        while let Some(call) = upcalls.next() {
            let attempt = || env.with_local_frame(LOCAL_REFS, |env| java.deliver(env, call));
            let delivered = catch_unwind(AssertUnwindSafe(attempt));
            env.exception_clear();
            match delivered {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::error!("la app no atendió un aviso: {error:#}"),
                Err(_) => log::error!("fallo interno al avisar a la app"),
            }
        }
        Ok(())
    });
    if let Err(error) = ended {
        log::error!("se terminó el hilo de avisos: {error:#}");
    }
}

/// Solo en el PC: manda a la app uno de cada aviso, para comprobar en una JVM que Kotlin
/// los recibe como son. Lo declara una prueba, `CoreHostTest.kt`.
#[cfg(not(target_os = "android"))]
pub const REHEARSAL: NativeMethod = native_method! {
    java_type = "dev.mirror.app.core.Rehearsal",
    error_policy = Throw,
    extern fn run(handle: jlong, examples: JString)
};

#[cfg(not(target_os = "android"))]
fn run<'local>(
    env: &mut Env<'local>,
    _: This<'local>,
    handle: jlong,
    examples: JString<'local>,
) -> Result<()> {
    use crate::contract::{EventJson, InputJson};
    use crate::upcalls::Cursor;
    use mirror_proto::session::{CursorShape, Point, TouchPoint};

    #[derive(serde::Deserialize)]
    struct Examples {
        events: Vec<EventJson>,
        inputs: Vec<InputJson>,
    }

    let host = host(handle)?;
    let upcalls = host.upcalls();
    let Examples { events, inputs } = serde_json::from_str(&examples.try_to_string(env)?)?;
    events.into_iter().for_each(|event| upcalls.event(event));
    upcalls.push(Upcall::Input(inputs));
    let touch = |id, x, y| TouchPoint { id, pos: Point { x, y } };
    upcalls.push(Upcall::TouchMove(vec![touch(0, 1, 65535), touch(9, 32768, 2)]));
    let rgba = (0..24).map(|i| i * 11).collect();
    upcalls.shape(CursorShape { id: u32::MAX, width: 3, height: 2, hot_x: 1, hot_y: 0, rgba });
    upcalls.push(Upcall::CaptureRefresh);
    upcalls.cursor(Cursor { x: 65535, y: 7, visible: true, shape: u32::MAX, echo: 12 });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    const NATIVE_CORE: &str =
        include_str!("../../../android/app/src/main/java/dev/mirror/app/core/NativeCore.kt");

    fn descriptor(kotlin: &str) -> &'static str {
        match kotlin.trim().trim_end_matches('?') {
            "" => "V",
            "Int" => "I",
            "Long" => "J",
            "Boolean" => "Z",
            "String" => "Ljava/lang/String;",
            "ByteArray" => "[B",
            "IntArray" => "[I",
            "Surface" => "Landroid/view/Surface;",
            "ByteBuffer" => "Ljava/nio/ByteBuffer;",
            "Listener" => "Ldev/mirror/app/core/NativeCore$Listener;",
            other => panic!("tipo de Kotlin sin traducir: {other}"),
        }
    }

    /// Funciones declaradas en Kotlin que empiezan por `prefix`, como nombre y firma.
    fn declared(prefix: &str) -> Vec<(String, String)> {
        let declarations = NATIVE_CORE.lines().filter_map(|line| line.trim().strip_prefix(prefix));
        let mut found: Vec<_> = declarations
            .map(|line| {
                let (name, rest) = line.split_once('(').unwrap();
                let (args, result) = rest.split_once(')').unwrap();
                let args = args.split(',').filter(|arg| !arg.trim().is_empty());
                let args: String = args.map(|arg| descriptor(arg.split_once(':').unwrap().1)).collect();
                let result = descriptor(result.trim().trim_start_matches(':'));
                (name.to_owned(), format!("({args}){result}"))
            })
            .collect();
        found.sort();
        found
    }

    /// Un nombre o un tipo distinto a cada lado solo se vería en el celular, al llamarlo.
    #[test]
    fn kotlin_declara_exactamente_las_funciones_que_hay() {
        let mut ours: Vec<_> = METHODS
            .iter()
            .map(|method| {
                // SAFETY: `NativeMethod` es una envoltura transparente de `JNINativeMethod`, y
                // sus textos son constantes.
                let raw = unsafe { &*std::ptr::from_ref(method).cast::<jni::sys::JNINativeMethod>() };
                let text = |text| unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
                (text(raw.name), text(raw.signature))
            })
            .collect();
        ours.sort();
        assert_eq!(ours, declared("external fun "));
        assert_eq!(ours.len(), 23);
    }

    #[test]
    fn el_oyente_tiene_exactamente_los_metodos_que_se_llaman() {
        let all = [ON_EVENT, ON_CURSOR, ON_CURSOR_SHAPE, ON_REMOTE_INPUT, ON_TOUCH_MOVE, ON_CAPTURE_REFRESH];
        let mut ours = all.map(|Callback(name, sig)| (name.to_string(), sig.sig().to_string()));
        ours.sort();
        assert_eq!(ours.to_vec(), declared("fun "));
    }
}
