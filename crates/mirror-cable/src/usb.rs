//! Qué ve Windows en sus puertos USB: si hay un celular enchufado, y por qué adb no lo encuentra.
//! Solo consulta.

use crate::{Absent, Brand};
use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;

/// Interfaz que registra el controlador de depuración; es la que busca adb.
const ADB_INTERFACE: GUID = GUID::from_u128(0xF72FE0D4_CBCB_407D_8814_9ED673D0DD6B);

/// Los de Apple también ofrecen sus fotos por USB, y Slipcast no los puede preparar.
const APPLE: &str = "VID_05AC";

pub(crate) fn explain_absence() -> Absent {
    let ids: Vec<String> = usb_devices().iter().flat_map(|device| compatible_ids(device)).collect();
    explain(&ids, adb_interface_present(), maker)
}

/// De qué marca es el celular enchufado. El número de un fabricante lo llevan también sus discos e impresoras:
/// solo se mira en lo que se ofrece como un celular.
fn maker() -> Brand {
    let is_phone =
        |device: &String| explain(&compatible_ids(device), false, Brand::default) != Absent::NoData;
    let brand = |device: String| {
        let said = [CM_DRP_MFG, CM_DRP_DEVICEDESC, CM_DRP_FRIENDLYNAME];
        brand_of(said.into_iter().flat_map(|which| property(&device, which)), &device)
    };
    usb_devices().into_iter().filter(is_phone).find_map(brand).unwrap_or_default()
}

/// `said`: lo que el celular le contó de sí mismo a Windows la primera vez que se conectó. Si no basta, queda el
/// número de su fabricante.
fn brand_of(mut said: impl Iterator<Item = String>, device: &str) -> Option<Brand> {
    said.find_map(|text| Brand::named(&text)).or_else(|| Brand::numbered(device))
}

/// Si hay un celular enchufado que se podría preparar, tenga o no activada la depuración. Es lo que ve
/// Windows: no usa adb ni toca el celular, y tarda unos milisegundos.
pub fn phone_plugged() -> bool {
    let candidates = usb_devices().into_iter().filter(|device| !device.to_ascii_uppercase().contains(APPLE));
    let ids: Vec<String> = candidates.flat_map(|device| compatible_ids(&device)).collect();
    explain(&ids, adb_interface_present(), Brand::default) != Absent::NoData
}

/// `ids`: identificadores compatibles de todo lo conectado por USB.
fn explain(ids: &[String], adb_driver: bool, maker: impl FnOnce() -> Brand) -> Absent {
    let any = |mark: &str| ids.iter().any(|id| id.to_ascii_uppercase().contains(mark));
    if adb_driver {
        Absent::Busy
    } else if any("CLASS_FF&SUBCLASS_42&PROT_01") {
        Absent::NoDriver(maker())
    } else if any("MS_COMP_MTP") || any("CLASS_06&SUBCLASS_01") {
        // Con la depuración apagada, Android siempre ofrece archivos (MTP) o fotos (PTP), aunque
        // esté en «solo cargar». Si no ofrece nada, el cable no lleva datos.
        Absent::DebuggingOff(maker())
    } else {
        Absent::NoData
    }
}

fn usb_devices() -> Vec<String> {
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut length = 0;
    unsafe {
        if CM_Get_Device_ID_List_SizeW(&mut length, w!("USB"), flags) != CR_SUCCESS {
            return Vec::new();
        }
        let mut list = vec![0; length as usize];
        if CM_Get_Device_ID_ListW(w!("USB"), &mut list, flags) != CR_SUCCESS {
            return Vec::new();
        }
        read_list(&list)
    }
}

fn compatible_ids(device: &str) -> Vec<String> {
    property(device, CM_DRP_COMPATIBLEIDS)
}

/// Lo que Windows guarda de un dispositivo: uno o varios textos.
fn property(device: &str, which: u32) -> Vec<String> {
    let name: Vec<u16> = device.encode_utf16().chain([0]).collect();
    let mut node = 0;
    let mut list = [0u16; 2048];
    let mut bytes = size_of_val(&list) as u32;
    unsafe {
        if CM_Locate_DevNodeW(&mut node, PCWSTR(name.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
            return Vec::new();
        }
        let buffer = Some(list.as_mut_ptr().cast());
        if CM_Get_DevNode_Registry_PropertyW(node, which, None, buffer, &mut bytes, 0) != CR_SUCCESS {
            return Vec::new();
        }
    }
    read_list(&list)
}

fn adb_interface_present() -> bool {
    let mut length = 0;
    let found = unsafe {
        CM_Get_Device_Interface_List_SizeW(
            &mut length,
            &ADB_INTERFACE,
            None,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    // Una lista vacía ocupa solo su terminador.
    found == CR_SUCCESS && length > 1
}

/// Textos terminados en cero, uno tras otro, hasta uno vacío.
fn read_list(list: &[u16]) -> Vec<String> {
    list.split(|&c| c == 0).take_while(|text| !text.is_empty()).map(String::from_utf16_lossy).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Identificadores como los da Windows para cada configuración USB de Android.
    #[test]
    fn explica_cada_caso() {
        let mtp = [r"USB\MS_COMP_MTP", r"USB\Class_ff&SubClass_ff&Prot_00"].map(String::from);
        let ptp = [r"USB\Class_06&SubClass_01&Prot_01".to_owned()];
        let adb = [r"USB\Class_ff&SubClass_42&Prot_01".to_owned()];
        let mouse = [r"USB\Class_03&SubClass_01&Prot_02", r"USB\COMPOSITE"].map(String::from);

        let samsung = Brand::named("samsung").unwrap();
        let explain = |ids: &[String], adb_driver| explain(ids, adb_driver, || samsung);
        assert_eq!(explain(&[], false), Absent::NoData);
        assert_eq!(explain(&mouse, false), Absent::NoData);
        assert_eq!(explain(&mtp, false), Absent::DebuggingOff(samsung));
        assert_eq!(explain(&ptp, false), Absent::DebuggingOff(samsung));
        assert_eq!(explain(&[mtp.as_slice(), &adb].concat(), false), Absent::NoDriver(samsung));
        assert_eq!(explain(&adb, true), Absent::Busy);
        let fastboot = [r"USB\Class_ff&SubClass_42&Prot_03".to_owned()];
        assert_eq!(explain(&fastboot, false), Absent::NoData);
    }

    #[test]
    fn reconoce_la_marca_por_lo_que_sabe_windows() {
        let brand = |said: &[&str], device: &str| brand_of(said.iter().map(|text| text.to_string()), device);
        let named = Brand::named;
        // Conectado como archivos, dice quién es.
        assert_eq!(brand(&["motorola", "moto g(60)"], r"USB\VID_18D1&PID_4EE1\ZY22"), named("motorola"));
        assert_eq!(
            brand(&["(Dispositivos MTP estándar)", "Redmi Note 13"], r"USB\VID_18D1&PID_4EE1\X"),
            named("redmi")
        );
        // En modo depuración Windows solo ve su propio controlador: queda el número.
        assert_eq!(brand(&["WinUsb", "ADB Interface"], r"USB\VID_04E8&PID_6860&MI_01\7&1"), named("samsung"));
        assert_eq!(brand(&["", "ADB Interface"], r"USB\VID_18D1&PID_4EE7\ZY22"), None);
        assert_eq!(brand(&[], r"USB\VID_05AC&PID_12A8\X"), None);
    }

    /// En cualquier PC con USB hay al menos un concentrador, un teclado o un ratón.
    #[test]
    fn lee_los_dispositivos_reales() {
        let devices = usb_devices();
        assert!(devices.iter().all(|d| d.starts_with(r"USB\")), "{} dispositivos", devices.len());
        assert!(devices.iter().any(|d| compatible_ids(d).iter().any(|id| id.starts_with(r"USB\"))));
        assert_eq!(compatible_ids(r"USB\VID_0000&PID_0000\NO-EXISTE"), Vec::<String>::new());
        assert_eq!(property(r"USB\VID_0000&PID_0000\NO-EXISTE", CM_DRP_MFG), Vec::<String>::new());
        assert!(devices.iter().any(|d| !property(d, CM_DRP_DEVICEDESC).is_empty()));
        explain_absence();
        maker();
        // Se mira cada segundo con la ventana abierta: tiene que costar poco.
        let start = std::time::Instant::now();
        let plugged = phone_plugged();
        println!("¿hay un celular enchufado? {plugged}, en {:?}", start.elapsed());
        assert!(start.elapsed().as_millis() < 200);
    }
}
