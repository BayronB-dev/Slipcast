//! La red y la energía vistas desde Windows: con qué tarjeta se podría encender este PC a
//! distancia, cuándo se duerme solo y cuándo cambian sus direcciones. Solo lee; no cambia
//! ninguna configuración.

use super::machine::{read_number, read_text};
use super::orders::Input;
use super::power::can_open_firmware;
use crate::win::{text, wait_any, Event};
use mirror_proto::ipc::{Answer, Board, SleepPlan, WakeStatus};
use std::ffi::c_void;
use std::io;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_BUFFER_OVERFLOW, HANDLE, HLOCAL, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemServices::{
    GUID_HIBERNATE_TIMEOUT, GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT,
};

/// Clase de Windows con los ajustes de cada tarjeta de red.
const ADAPTERS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";
/// Lo que la placa y el fabricante escribieron de este equipo.
const MACHINE: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
/// La opción de encender el PC estando apagado: cada fabricante de tarjetas de red la llama a su manera.
const FROM_SHUTDOWN: [&str; 5] = [
    // Realtek
    "S5WakeOnLan",
    // Killer y Qualcomm Atheros
    "ShutdownWake",
    // JMicron
    "WakeFromS5",
    // NVIDIA nForce
    "EthWOLFromPowerOff",
    // Intel, con el controlador de su página
    "EnablePME",
];
/// Un cambio de red llega como una ráfaga de avisos.
const SETTLE: Duration = Duration::from_millis(500);
/// Quien acaba de arreglar algo en Windows espera verlo en la ventana.
const REFRESH: Duration = Duration::from_secs(60);
/// Y lo que cuesta caro mirar, si no hay nada que arreglar: ver [`Wakers`].
const LONG_REFRESH: Duration = Duration::from_secs(600);

fn status_with(adapter: Option<Adapter>, wakers: &mut Wakers) -> WakeStatus {
    let session = r"SYSTEM\CurrentControlSet\Control\Session Manager\Power";
    let machine = |name: &str| read_text(MACHINE, name).unwrap_or_default();
    let of_windows = WakeStatus {
        fast_startup_off: read_number(session, "HiberbootEnabled").unwrap_or(0) == 0,
        can_open_firmware: can_open_firmware(),
        board: board(&machine("SystemManufacturer"), &machine("BaseBoardManufacturer")),
        model: model(&machine("SystemProductName"), &machine("BaseBoardProduct")),
        sleep: sleep_plan(&capabilities(), plugged(&GUID_STANDBY_TIMEOUT), plugged(&GUID_HIBERNATE_TIMEOUT)),
        ..WakeStatus::default()
    };
    let Some(adapter) = adapter else { return of_windows };
    let settings = (0..200).map(|index| format!("{ADAPTERS}\\{index:04}")).find(|key| {
        read_text(key, "NetCfgInstanceId").is_some_and(|id| id.eq_ignore_ascii_case(&adapter.id))
    });
    let read = |inside: &str, name: &str| read_text(&format!("{}{inside}", settings.as_ref()?), name);
    let (from_shutdown, shutdown_option) = from_shutdown(read);
    let waking = wakers.of(&adapter);
    WakeStatus {
        armed: armed(waking, read("", "*WakeOnMagicPacket").as_deref()),
        from_shutdown,
        shutdown_option,
        wired: adapter.wired,
        mac: Some(adapter.mac),
        adapter: Some(adapter.name),
        ..of_windows
    }
}

/// Si la tarjeta puede despertar el PC. Lo que Windows no cuenta de ella no se da por malo.
fn armed(waking: Waking, magic_packet: Option<&str>) -> Answer {
    // Si la opción falta, la tarjeta atiende: es lo que dice Microsoft de ella.
    match waking {
        _ if magic_packet == Some("0") => Answer::No,
        Waking::Allowed => Answer::Yes,
        Waking::Forbidden => Answer::No,
        Waking::Untold => Answer::Unknown,
    }
}

/// Si puede encenderlo estando apagado, y la opción tal como se ve en Windows: su nombre y el valor que la
/// activa. `read` lee de la tarjeta: en qué clave de dentro, y el valor.
fn from_shutdown(read: impl Fn(&str, &str) -> Option<String>) -> (Answer, Option<(String, String)>) {
    let found = FROM_SHUTDOWN.iter().find_map(|name| match read("", name)?.as_str() {
        "1" => Some((name, Answer::Yes)),
        "0" => Some((name, Answer::No)),
        _ => None,
    });
    let Some((name, answer)) = found else { return (Answer::Unknown, None) };
    let params = format!(r"\Ndi\Params\{name}");
    let value = read(&format!(r"{params}\enum"), "1");
    (answer, read(&params, "ParamDesc").zip(value))
}

/// De quién son los pasos del BIOS. Un equipo de marca lleva el suyo aunque la placa sea de otro.
fn board(system: &str, base_board: &str) -> Board {
    let (system, base_board) = (system.trim().to_lowercase(), base_board.to_lowercase());
    if system == "hp" || system.contains("hewlett") {
        return Board::Hp;
    }
    if system.contains("lenovo") {
        return Board::Lenovo;
    }
    if system.contains("dell") || system.contains("acer") {
        return Board::Other;
    }
    let makers = [
        ("asus", Board::Asus),
        ("micro-star", Board::Msi),
        ("gigabyte", Board::Gigabyte),
        ("asrock", Board::Asrock),
    ];
    makers.iter().find(|(name, _)| base_board.contains(name)).map_or(Board::Other, |(_, board)| *board)
}

/// Cómo buscarlo. En un PC montado por piezas, lo del equipo es relleno y vale el nombre de la placa.
fn model(system: &str, base_board: &str) -> String {
    let filler = |name: &str| {
        let name = name.to_lowercase();
        ["", "system product name", "to be filled by o.e.m.", "default string"].contains(&name.as_str())
    };
    let names = [system, base_board].map(str::trim);
    names.into_iter().find(|name| !filler(name)).unwrap_or_default().to_owned()
}

/// Cuándo se duerme solo, enchufado. Los plazos son los del plan de energía en uso: cero es nunca.
fn sleep_plan(can: &SYSTEM_POWER_CAPABILITIES, suspend_s: u32, hibernate_s: u32) -> SleepPlan {
    let suspends = can.SystemS3 || can.AoAc;
    let hibernates = can.SystemS4 && can.HiberFilePresent;
    let after = [(suspends, suspend_s), (hibernates, hibernate_s)];
    SleepPlan {
        after_s: after.into_iter().filter(|(can, after_s)| *can && *after_s > 0).map(|(_, s)| s).min(),
        modern: can.AoAc,
        // La de respaldo de uno de escritorio también es una batería.
        battery: can.SystemBatteriesPresent && !can.BatteriesAreShortTerm,
    }
}

fn capabilities() -> SYSTEM_POWER_CAPABILITIES {
    let mut can = SYSTEM_POWER_CAPABILITIES::default();
    // Si fallara queda a cero: que no puede nada, y entonces tampoco se duerme.
    unsafe { GetPwrCapabilities(&mut can) };
    can
}

/// Un plazo del plan de energía en uso, en segundos, con el PC enchufado.
fn plugged(setting: &GUID) -> u32 {
    let mut scheme = std::ptr::null_mut();
    let mut seconds = 0;
    unsafe {
        if PowerGetActiveScheme(None, &mut scheme) != NO_ERROR {
            return 0;
        }
        let group = Some(&GUID_SLEEP_SUBGROUP as *const GUID);
        let read = PowerReadACValueIndex(None, Some(scheme), group, Some(setting), &mut seconds);
        LocalFree(Some(HLOCAL(scheme.cast())));
        if read == NO_ERROR {
            seconds
        } else {
            0
        }
    }
}

struct Adapter {
    id: String,
    name: String,
    mac: [u8; 6],
    wired: bool,
}

/// La tarjeta de verdad por la que se sale a internet, mejor si es por cable.
fn main_adapter() -> Option<Adapter> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    // Alineado como pide la lista; crece si no cabe.
    let mut buffer = vec![0u64; 4096];
    let mut size = 0;
    for _ in 0..4 {
        size = (buffer.len() * 8) as u32;
        let list = Some(buffer.as_mut_ptr().cast());
        match unsafe { GetAdaptersAddresses(AF_UNSPEC.0.into(), flags, None, list, &mut size) } {
            0 => break,
            code if code == ERROR_BUFFER_OVERFLOW.0 => buffer.resize(size as usize / 8 + 1, 0),
            _ => return None,
        }
        size = 0;
    }
    if size == 0 {
        return None;
    }
    let mut found = Vec::new();
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // Cada elemento lo puso Windows dentro del mismo búfer.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.Next;
        let wired = entry.IfType == IF_TYPE_ETHERNET_CSMACD;
        let usable = entry.OperStatus == IfOperStatusUp
            && (wired || entry.IfType == IF_TYPE_IEEE80211)
            && !entry.FirstGatewayAddress.is_null()
            && entry.PhysicalAddressLength == 6
            && is_hardware(entry);
        if !usable {
            continue;
        }
        let mut mac = [0; 6];
        mac.copy_from_slice(&entry.PhysicalAddress[..6]);
        let id = unsafe { entry.AdapterName.to_string() }.unwrap_or_default();
        let name = unsafe { text(PCWSTR(entry.Description.0)) };
        found.push(Adapter { id, name, mac, wired });
    }
    found.sort_by_key(|adapter| !adapter.wired);
    found.into_iter().next()
}

/// Hyper-V, WSL y las VPN crean tarjetas que parecen de verdad.
fn is_hardware(entry: &IP_ADAPTER_ADDRESSES_LH) -> bool {
    let mut row = MIB_IF_ROW2 { InterfaceLuid: entry.Luid, ..Default::default() };
    let known = unsafe { GetIfEntry2(&mut row) } == NO_ERROR;
    known && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
}

/// Lo que dice Windows de un dispositivo que quizá despierte el equipo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waking {
    Allowed,
    /// Podría, si en sus propiedades se le dejara.
    Forbidden,
    Untold,
}

/// Preguntarle a Windows qué dispositivos despiertan el equipo le cuesta un tercio de segundo de procesador, y
/// esto se mira cada minuto: solo se repite enseguida si hay algo que la persona pueda estar arreglando.
#[derive(Default)]
struct Wakers(Option<(Instant, String, Waking)>);

impl Wakers {
    fn of(&mut self, adapter: &Adapter) -> Waking {
        let same = self.0.as_ref().filter(|(_, name, _)| *name == adapter.name);
        let known = same.filter(|(at, _, waking)| {
            let patience = if adapter.wired && *waking == Waking::Forbidden { REFRESH } else { LONG_REFRESH };
            at.elapsed() < patience
        });
        if let Some((.., waking)) = known {
            return *waking;
        }
        let waking = waking(&adapter.name);
        self.0 = Some((Instant::now(), adapter.name.clone(), waking));
        waking
    }
}

fn waking(name: &str) -> Waking {
    let wakes = PDCAP_WAKE_FROM_S1_SUPPORTED.0
        | PDCAP_WAKE_FROM_S2_SUPPORTED.0
        | PDCAP_WAKE_FROM_S3_SUPPORTED.0
        | PDCAP_WAKE_FROM_S0_SUPPORTED.0;
    let device = |index: u32, which: u32| {
        let mut device = [0u16; 512];
        let mut size = size_of_val(&device) as u32;
        let target = Some(device.as_mut_ptr().cast());
        let filter = DEVICEPOWER_FILTER_DEVICES_PRESENT | which;
        unsafe { DevicePowerEnumDevices(index, filter, wakes, target, &mut size) }
            .then(|| unsafe { text(PCWSTR(device.as_ptr())) })
    };
    let is_among = |which| (0..256).map_while(|index| device(index, which)).any(|device| device == name);
    // La lista se hace aquí, y es lo que cuesta.
    unsafe { DevicePowerOpen(None) };
    let waking = if is_among(DEVICEPOWER_FILTER_WAKEENABLED) {
        Waking::Allowed
    } else if is_among(DEVICEPOWER_FILTER_WAKEPROGRAMMABLE) {
        Waking::Forbidden
    } else {
        Waking::Untold
    };
    unsafe { DevicePowerClose() };
    waking
}

/// Cuenta cómo está la red al empezar y cada vez que cambia. Al soltarlo, para.
pub struct NetworkWatch {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl NetworkWatch {
    pub fn start(inbox: crossbeam_channel::Sender<Input>) -> io::Result<Self> {
        let stop = Arc::new(Event::manual()?);
        let ending = stop.clone();
        // Todo en su hilo: con el disco ocupado, la primera llamada a estas funciones de
        // Windows puede tardar segundos.
        let watch = move || {
            let mut wakers = Wakers::default();
            let mut look = || status_with(main_adapter(), &mut wakers);
            let mut status = look();
            let changed = match Changed::watch() {
                Ok(changed) => changed,
                Err(error) => {
                    log::warn!("no se sabrá cuándo cambia la red: {error}");
                    let _ = inbox.send(Input::Wake(status));
                    return;
                }
            };
            loop {
                let _ = inbox.send(Input::Wake(status));
                match wait_any(&[ending.raw(), changed.event.raw()], Some(REFRESH)) {
                    Some(0) => return,
                    None => {}
                    Some(_) => {
                        if wait_any(&[ending.raw()], Some(SETTLE)).is_some() {
                            return;
                        }
                        // Los que llegaron mientras tanto son del mismo cambio.
                        let _ = changed.event.is_set();
                        let _ = inbox.send(Input::NetworkChanged);
                    }
                }
                status = look();
            }
        };
        let thread = std::thread::Builder::new().name("red-cambios".into()).spawn(watch)?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Se enciende cuando Windows cambia alguna dirección propia.
struct Changed {
    event: Box<Event>,
    registration: HANDLE,
}

// El identificador se puede cancelar desde cualquier hilo.
unsafe impl Send for Changed {}

impl Changed {
    fn watch() -> io::Result<Self> {
        unsafe extern "system" fn on_change(
            event: *const c_void,
            _row: *const MIB_UNICASTIPADDRESS_ROW,
            _kind: MIB_NOTIFICATION_TYPE,
        ) {
            unsafe { &*event.cast::<Event>() }.set();
        }
        let event = Box::new(Event::auto()?);
        let context = Some((&raw const *event).cast());
        let mut registration = HANDLE::default();
        let code = unsafe {
            NotifyUnicastIpAddressChange(AF_UNSPEC, Some(on_change), context, false, &mut registration)
        };
        if code != NO_ERROR {
            return Err(io::Error::from_raw_os_error(code.0 as i32));
        }
        Ok(Self { event, registration })
    }
}

impl Drop for Changed {
    fn drop(&mut self) {
        // Vuelve cuando ya no puede llegar ningún aviso más.
        let _ = unsafe { CancelMibChangeNotify2(self.registration) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Answer::{No, Unknown, Yes};

    /// Lo que hay en el registro de una tarjeta: clave de dentro, valor y texto.
    fn card<'a>(values: &'a [(&str, &str, &str)]) -> impl Fn(&str, &str) -> Option<String> + 'a {
        |inside, name| {
            let found = values.iter().find(|(at, value, _)| (*at, *value) == (inside, name));
            found.map(|(.., text)| (*text).to_owned())
        }
    }

    /// Sacado de los controladores que trae Windows. Decir que falta algo que no falta manda a la persona a
    /// arreglar lo que está bien.
    #[test]
    fn cada_tarjeta_llama_a_su_manera_a_encender_estando_apagado() {
        let option = |name: &str, value: &str| Some((name.to_owned(), value.to_owned()));
        let realtek = |value| {
            let params = r"\Ndi\Params\S5WakeOnLan";
            [
                ("", "S5WakeOnLan", value),
                (params, "ParamDesc", "Shutdown Wake-On-Lan"),
                (r"\Ndi\Params\S5WakeOnLan\enum", "0", "Disabled"),
                (r"\Ndi\Params\S5WakeOnLan\enum", "1", "Enabled"),
            ]
        };
        let shown = option("Shutdown Wake-On-Lan", "Enabled");
        assert_eq!(from_shutdown(card(&realtek("1"))), (Yes, shown.clone()));
        assert_eq!(from_shutdown(card(&realtek("0"))), (No, shown));
        // Algunos modelos la tienen apagada y ni siquiera la enseñan.
        assert_eq!(from_shutdown(card(&realtek("0")[..1])), (No, None));
        let killer = [
            ("", "ShutdownWake", "1"),
            (r"\Ndi\Params\ShutdownWake", "ParamDesc", "Shutdown Wake Up"),
            (r"\Ndi\Params\ShutdownWake\enum", "1", "On"),
        ];
        assert_eq!(from_shutdown(card(&killer)), (Yes, option("Shutdown Wake Up", "On")));
        for (name, value, answer) in [
            ("ShutdownWake", "0", No),
            ("WakeFromS5", "1", Yes),
            ("EthWOLFromPowerOff", "0", No),
            ("EnablePME", "0", No),
            // Lo que no se ha visto en ningún controlador no se da por bueno ni por malo.
            ("WakeFromShutdown", "0", Unknown),
            ("WakeFromPowerOff", "1", Unknown),
            ("*WakeOnMagicPacket", "0", Unknown),
            ("S5WakeOnLan", "algo", Unknown),
        ] {
            assert_eq!(from_shutdown(card(&[("", name, value)])), (answer, None), "{name} = {value}");
        }
        // Las de Intel por cable no traen ninguna.
        assert_eq!(from_shutdown(card(&[])), (Unknown, None));
    }

    #[test]
    fn despertar_dormido_lo_deciden_windows_y_la_tarjeta() {
        for (waking, magic_packet, answer) in [
            (Waking::Allowed, Some("1"), Yes),
            (Waking::Allowed, None, Yes),
            (Waking::Allowed, Some("0"), No),
            (Waking::Forbidden, Some("1"), No),
            (Waking::Forbidden, None, No),
            (Waking::Untold, None, Unknown),
            (Waking::Untold, Some("1"), Unknown),
            (Waking::Untold, Some("0"), No),
        ] {
            assert_eq!(armed(waking, magic_packet), answer, "{waking:?} {magic_packet:?}");
        }
    }

    /// Lo caro solo se repite cada minuto mientras haya algo que arreglar.
    #[test]
    fn lo_que_cuesta_caro_no_se_mira_cada_minuto() {
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds)).unwrap();
        // Con un nombre que Windows no conoce, mirar de verdad contesta que no sabe nada.
        let adapter = |wired| Adapter { id: String::new(), name: "no existe".into(), mac: [1; 6], wired };
        let after = |seconds, waking, wired| {
            let mut wakers = Wakers(Some((ago(seconds), "no existe".into(), waking)));
            wakers.of(&adapter(wired))
        };
        assert_eq!(after(500, Waking::Allowed, true), Waking::Allowed);
        assert_eq!(after(700, Waking::Allowed, true), Waking::Untold);
        assert_eq!(after(30, Waking::Forbidden, true), Waking::Forbidden);
        assert_eq!(after(70, Waking::Forbidden, true), Waking::Untold, "quizá lo acaban de arreglar");
        assert_eq!(after(70, Waking::Forbidden, false), Waking::Forbidden, "por Wi-Fi no serviría");
        let mut wakers = Wakers(Some((ago(1), "otra".into(), Waking::Allowed)));
        assert_eq!(wakers.of(&adapter(true)), Waking::Untold, "cambió de tarjeta");
    }

    #[test]
    fn se_reconoce_de_quien_es_el_bios() {
        for (system, base_board, expected) in [
            ("ASUS", "ASUSTeK COMPUTER INC.", Board::Asus),
            ("Micro-Star International Co., Ltd.", "Micro-Star International Co., Ltd.", Board::Msi),
            ("Gigabyte Technology Co., Ltd.", "Gigabyte Technology Co., Ltd.", Board::Gigabyte),
            ("To Be Filled By O.E.M.", "ASRock", Board::Asrock),
            ("HP", "HP", Board::Hp),
            ("Hewlett-Packard", "Foxconn", Board::Hp),
            ("LENOVO", "LENOVO", Board::Lenovo),
            // Un equipo de marca lleva su propio BIOS aunque la placa sea de otro.
            ("Dell Inc.", "Dell Inc.", Board::Other),
            ("Acer", "Micro-Star International Co., Ltd.", Board::Other),
            ("Shuttle Inc.", "Shuttle Inc.", Board::Other),
            ("", "", Board::Other),
        ] {
            assert_eq!(board(system, base_board), expected, "{system} / {base_board}");
        }
        assert_eq!(model("System Product Name", "PRIME B450M-A II"), "PRIME B450M-A II");
        assert_eq!(model("To be filled by O.E.M.", "B650M Pro RS"), "B650M Pro RS");
        assert_eq!(model(" HP EliteDesk 800 G4 SFF ", "83E1"), "HP EliteDesk 800 G4 SFF");
        assert_eq!(model("Default string", "Default string"), "");
        assert_eq!(model("", ""), "");
    }

    #[test]
    fn se_sabe_cuando_se_duerme_solo() {
        type Can = SYSTEM_POWER_CAPABILITIES;
        let normal = Can { SystemS3: true, ..Can::default() };
        let modern = Can { AoAc: true, ..Can::default() };
        let hibernates = Can { SystemS4: true, HiberFilePresent: true, ..Can::default() };
        let both = Can { SystemS3: true, ..hibernates };
        let no_file = Can { SystemS4: true, ..Can::default() };
        for (can, suspend_s, hibernate_s, after_s) in [
            (normal, 900, 0, Some(900)),
            (modern, 300, 0, Some(300)),
            (hibernates, 900, 10_800, Some(10_800)),
            (both, 1_800, 900, Some(900)),
            (both, 0, 0, None),
            // Un plazo para algo que este equipo no sabe hacer.
            (Can::default(), 900, 900, None),
            (no_file, 0, 900, None),
        ] {
            let plan = sleep_plan(&can, suspend_s, hibernate_s);
            assert_eq!(plan.after_s, after_s, "{suspend_s} {hibernate_s}");
            assert_eq!(plan.modern, can.AoAc);
        }
        let laptop = Can { SystemBatteriesPresent: true, ..normal };
        assert!(sleep_plan(&laptop, 900, 0).battery && !sleep_plan(&normal, 900, 0).battery);
        // La batería de respaldo de uno de escritorio no lo hace portátil.
        let backed = Can { BatteriesAreShortTerm: true, ..laptop };
        assert!(!sleep_plan(&backed, 900, 0).battery);
    }

    #[test]
    fn el_estado_del_encendido_es_coherente() {
        let status = status_with(main_adapter(), &mut Wakers::default());
        println!("{status:?}");
        assert_eq!(status.adapter.is_some(), status.mac.is_some());
        assert_ne!(status.mac, Some([0; 6]));
        assert!(status.adapter.is_some() || !(status.armed == Answer::Yes || status.wired));
        assert!(status.shutdown_option.is_none() || status.from_shutdown != Unknown);
    }

    /// Se repite cada minuto, así que tiene que ser poca cosa:
    /// `cargo test -p mirror-host --lib mide_lo_que_cuesta -- --ignored --nocapture`
    #[test]
    #[ignore = "solo mide"]
    fn mide_lo_que_cuesta_mirar_el_encendido() {
        let time = |what: &str, work: &dyn Fn()| {
            for _ in 0..4 {
                let start = std::time::Instant::now();
                work();
                println!("{what}: {:?}", start.elapsed());
            }
        };
        time("todo la primera vez", &|| _ = status_with(main_adapter(), &mut Wakers::default()));
        let wakers = std::cell::RefCell::default();
        time("cada minuto", &|| _ = status_with(main_adapter(), &mut wakers.borrow_mut()));
    }

    /// Con el cable suelto o el router apagado, lo que depende de Windows se sigue sabiendo. Decir que el
    /// inicio rápido está activado mandaría a buscar algo que no hay que arreglar.
    #[test]
    fn sin_red_no_se_inventa_lo_que_falta() {
        let session = r"SYSTEM\CurrentControlSet\Control\Session Manager\Power";
        let fast_startup = read_number(session, "HiberbootEnabled").unwrap_or(0) != 0;
        let status = status_with(None, &mut Wakers::default());
        assert_eq!(status.fast_startup_off, !fast_startup);
        assert!(!status.wired && status.mac.is_none());
    }

    #[test]
    fn cuenta_el_estado_al_empezar_y_para_enseguida() {
        let (inbox, received) = crossbeam_channel::unbounded();
        let watch = NetworkWatch::start(inbox).unwrap();
        assert!(matches!(received.recv_timeout(Duration::from_secs(10)), Ok(Input::Wake(_))));
        let start = std::time::Instant::now();
        drop(watch);
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
